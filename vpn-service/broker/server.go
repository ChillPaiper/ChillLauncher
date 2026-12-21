// Package broker coordinates room membership. No gameplay passes between peers here.
package broker

import (
	"context"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"regexp"
	"sync"
	"time"

	"chilllauncher/vpn/internal/keepalive"
	"chilllauncher/vpn/protocol"
	"github.com/coder/websocket"
)

const Alphabet = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"

var CodePattern = regexp.MustCompile(`^[ABCDEFGHJKLMNPQRSTUVWXYZ23456789]{6}$`)

type Join struct {
	Registration  string   `json:"registration,omitempty"`
	SignedProfile string   `json:"signedProfile,omitempty"`
	DirectOnly    bool     `json:"directOnly,omitempty"`
	Type          string   `json:"type"`
	Code          string   `json:"code,omitempty"`
	Port          uint16   `json:"port,omitempty"`
	Public        string   `json:"public"`
	Token         string   `json:"token,omitempty"`
	Profile       *Profile `json:"profile,omitempty"`
}
type Member struct {
	Slot      byte     `json:"slot"`
	Public    string   `json:"public"`
	Endpoint  string   `json:"endpoint,omitempty"`
	Profile   *Profile `json:"profile,omitempty"`
	Connected bool     `json:"connected"`
}
type Welcome struct {
	Permanent     bool     `json:"permanent,omitempty"`
	SignedProfile string   `json:"signedProfile,omitempty"`
	DirectOnly    bool     `json:"directOnly,omitempty"`
	Type          string   `json:"type"`
	Code          string   `json:"code"`
	Room          string   `json:"room"`
	Slot          byte     `json:"slot"`
	Port          uint16   `json:"port"`
	Token         string   `json:"token"`
	UDPKey        string   `json:"udpKey"`
	UDPPort       int      `json:"udpPort"`
	UDPHost       string   `json:"udpHost,omitempty"`
	Members       []Member `json:"members"`
	WorldPort     uint16   `json:"worldPort,omitempty"`
}
type Update struct {
	Type      string   `json:"type"`
	Members   []Member `json:"members"`
	WorldPort uint16   `json:"worldPort,omitempty"`
	LeftSlot  byte     `json:"leftSlot,omitempty"`
}
type outgoing struct {
	kind websocket.MessageType
	data []byte
}
type peer struct {
	conn          *websocket.Conn
	room          *room
	slot          byte
	public, token string
	profile       *Profile
	udpKey        []byte
	udpCounter    uint64
	endpoint      string
	lastBind      time.Time
	queue         chan outgoing
	cancel        context.CancelFunc
	connected     bool
	awaitWelcome  bool
}
type room struct {
	permanent     bool
	signedProfile string
	directOnly    bool
	inviteCode    string
	inviteExpires time.Time
	code, id      string
	port          uint16
	worldPort     uint16
	members       map[byte]*peer
	created       time.Time
}
type budget struct {
	at       time.Time
	attempts int
}
type Server struct {
	mu            sync.Mutex
	rooms         map[string]*room
	tokens        map[string]*peer
	sources       map[string]budget
	clients       int
	udpPort       int
	udp           *net.UDPConn
	CodeGenerator func() (string, error)
	UDPHost       string
}

// A short network interruption must not delete a room or reassign its IPs.
const ResumeGrace = 90 * time.Second

func New(udpPort int) *Server {
	return &Server{rooms: map[string]*room{}, tokens: map[string]*peer{}, sources: map[string]budget{}, udpPort: udpPort, CodeGenerator: MakeCode}
}
func MakeCode() (string, error) {
	var entropy [6]byte
	if _, e := rand.Read(entropy[:]); e != nil {
		return "", e
	}
	for i := range entropy {
		entropy[i] = Alphabet[int(entropy[i])&31]
	}
	return string(entropy[:]), nil
}
func randomID(n int) (string, error) {
	b := make([]byte, n)
	if _, e := rand.Read(b); e != nil {
		return "", e
	}
	return hex.EncodeToString(b), nil
}
func (s *Server) allocateCode() (string, error) {
	for i := 0; i < 128; i++ {
		code, e := s.CodeGenerator()
		if e != nil {
			return "", e
		}
		if !CodePattern.MatchString(code) {
			return "", errors.New("invalid generated code")
		}
		if s.rooms[code] == nil && s.invitedRoom(code) == nil {
			return code, nil
		}
	}
	return "", errors.New("unable to allocate room code")
}
func (r *room) capacity() int {
	if r.permanent {
		return protocol.Participants
	}
	return protocol.LegacyParticipants
}
func participant(p *peer) Member {
	m := Member{Slot: p.slot, Public: p.public, Endpoint: p.endpoint, Connected: p.connected}
	// A server has no avatar roster. Keep the 254-slot control frame small.
	if !p.room.permanent {
		m.Profile = p.profile
	}
	return m
}
func members(r *room) []Member {
	out := make([]Member, 0, len(r.members))
	for i := byte(1); int(i) <= r.capacity(); i++ {
		if p := r.members[i]; p != nil {
			out = append(out, participant(p))
		}
	}
	return out
}
func enqueue(p *peer, v any) bool {
	data, e := json.Marshal(v)
	if e != nil {
		return false
	}
	select {
	case p.queue <- outgoing{websocket.MessageText, data}:
		return true
	default:
		p.cancel()
		return false
	}
}
func (s *Server) broadcast(r *room) {
	s.broadcastChange(r, 0)
}
func membersFor(r *room, recipient *peer) []Member {
	if r.permanent && recipient.slot != 1 {
		return []Member{participant(r.members[1]), participant(recipient)}
	}
	out := members(r)
	// В ChillServer гости обмениваются пакетами только с хостом.
	if r.directOnly && recipient.slot != 1 {
		for i, m := range out {
			if m.Slot != 1 && m.Slot != recipient.slot {
				out[i].Endpoint = ""
			}
		}
	}
	return out
}
func (s *Server) broadcastChange(r *room, left byte) {
	value := Update{Type: "members", WorldPort: r.worldPort, LeftSlot: left}
	if !r.directOnly {
		value.Members = members(r)
	}
	for _, p := range r.members {
		if p.connected && !p.awaitWelcome {
			if r.directOnly {
				value.Members = membersFor(r, p)
			}
			enqueue(p, value)
		}
	}
}
func (s *Server) join(p *peer, message Join) (Welcome, error) {
	if err := ValidateProfile(message.Profile); err != nil {
		return Welcome{}, err
	}
	key, e := base64.StdEncoding.DecodeString(message.Public)
	if e != nil || len(key) != 32 {
		return Welcome{}, errors.New("invalid public key")
	}
	zero := true
	for _, b := range key {
		zero = zero && b == 0
	}
	if zero {
		return Welcome{}, errors.New("invalid public key")
	}
	token, e := randomID(16)
	if e != nil {
		return Welcome{}, e
	}
	udpKey := make([]byte, 32)
	if _, e = rand.Read(udpKey); e != nil {
		return Welcome{}, e
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	var r *room
	var permanentCode string
	if message.Registration != "" {
		if !message.DirectOnly || message.Type != "create" || message.SignedProfile == "" {
			return Welcome{}, errors.New("invalid room registration")
		}
		permanentCode, e = ServerCode(message.Registration)
		if e != nil {
			return Welcome{}, e
		}
	}
	if message.Type == "resume" {
		old := s.tokens[message.Token]
		if old == nil || old.room == nil || old.public != message.Public || old.room.code != message.Code {
			return Welcome{}, errors.New("room session expired")
		}
		r = old.room
		if r.directOnly != message.DirectOnly {
			return Welcome{}, errors.New("direct-only mode mismatch")
		}
		p.slot, token, udpKey = old.slot, old.token, old.udpKey
		p.profile = old.profile
		p.udpCounter, p.endpoint, p.lastBind = old.udpCounter, old.endpoint, old.lastBind
		old.room = nil // A late close from the old connection cannot remove its replacement.
		old.cancel()
	} else if message.Type == "create" {
		if previous := s.invitedRoom(permanentCode); previous != nil {
			if previous.members[1].connected {
				return Welcome{}, errors.New("server room already active")
			}
			// A freshly authenticated host can replace its own disconnected
			// session without waiting for the old resume lease to expire.
			s.removeLocked(previous.members[1])
		}
		if len(s.rooms) >= 200 {
			return Welcome{}, errors.New("room capacity reached")
		}
		code, e := s.allocateCode()
		if e != nil {
			return Welcome{}, e
		}
		id, e := randomID(16)
		if e != nil {
			return Welcome{}, e
		}
		if len(message.SignedProfile) > 2048 || (!message.DirectOnly && message.SignedProfile != "") {
			return Welcome{}, errors.New("invalid signed profile")
		}
		if message.DirectOnly && !validGamePort(message.Port) {
			return Welcome{}, errors.New("direct-only port required")
		}
		r = &room{permanent: permanentCode != "", inviteCode: permanentCode, signedProfile: message.SignedProfile, directOnly: message.DirectOnly, code: code, id: id, port: message.Port, members: map[byte]*peer{}, created: time.Now()}
		s.rooms[code] = r
		p.slot = 1
	} else if message.Type == "join" {
		if !CodePattern.MatchString(message.Code) && !(message.DirectOnly && ServerCodePattern.MatchString(message.Code)) {
			return Welcome{}, errors.New("invalid room code")
		}
		r = s.rooms[message.Code]
		if message.DirectOnly {
			r = s.invitedRoom(message.Code)
			if r == nil || r.members[1] == nil || !r.members[1].connected {
				return Welcome{}, errors.New("invite invalid or host unavailable")
			}
		} else if r != nil && r.directOnly {
			return Welcome{}, errors.New("direct-only mode mismatch")
		}
		if r == nil {
			return Welcome{}, errors.New("room not found")
		}
		if len(r.members) >= r.capacity() {
			return Welcome{}, errors.New("room is full")
		}
		if r.directOnly && !r.permanent {
			r.inviteCode = ""
		}
		for slot := byte(2); int(slot) <= r.capacity(); slot++ {
			if r.members[slot] == nil {
				p.slot = slot
				break
			}
		}
	} else {
		return Welcome{}, errors.New("first message must create or join")
	}
	p.room = r
	p.public = message.Public
	if message.Type != "resume" {
		p.profile = message.Profile
	}
	p.token = token
	p.udpKey = udpKey
	p.connected = true
	r.members[p.slot] = p
	s.tokens[token] = p
	welcome := Welcome{Permanent: r.permanent, SignedProfile: r.signedProfile, DirectOnly: r.directOnly, Type: "welcome", Code: r.code, Room: r.id, Slot: p.slot, Port: r.port, Token: token, UDPKey: base64.StdEncoding.EncodeToString(udpKey), UDPPort: s.udpPort, UDPHost: s.UDPHost, Members: membersFor(r, p), WorldPort: r.worldPort}
	return welcome, nil
}
func (s *Server) detach(p *peer) {
	s.mu.Lock()
	if p.room == nil || p.room.members[p.slot] != p {
		s.mu.Unlock()
		return
	}
	p.connected = false
	if p.slot == 1 && p.room.directOnly && !p.room.permanent {
		p.room.inviteCode = ""
	}
	s.broadcast(p.room)
	s.mu.Unlock()
	time.AfterFunc(ResumeGrace, func() {
		s.mu.Lock()
		defer s.mu.Unlock()
		if p.room != nil && p.room.members[p.slot] == p && !p.connected {
			s.dropLocked(p, false)
		}
	})
}
func (s *Server) remove(p *peer) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.removeLocked(p)
}
func (s *Server) removeLocked(p *peer) {
	s.dropLocked(p, true)
}
func (s *Server) dropLocked(p *peer, explicit bool) {
	if p.room == nil {
		return
	}
	r := p.room
	p.room = nil
	delete(s.tokens, p.token)
	delete(r.members, p.slot)
	if p.slot == 1 {
		delete(s.rooms, r.code)
		for _, other := range r.members {
			delete(s.tokens, other.token)
			other.room = nil
			other.cancel()
		}
		return
	}
	if s.rooms[r.code] == r {
		if explicit && r.directOnly {
			s.broadcastChange(r, p.slot)
		} else {
			s.broadcast(r)
		}
	}
}
func (s *Server) allowSource(address string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now()
	for k, v := range s.sources {
		if now.Sub(v.at) > time.Minute {
			delete(s.sources, k)
		}
	}
	b, exists := s.sources[address]
	if !exists && len(s.sources) >= 4096 {
		return false
	}
	if now.Sub(b.at) > time.Minute {
		b = budget{at: now}
	}
	b.attempts++
	s.sources[address] = b
	if b.attempts > 32 || s.clients >= 512 {
		return false
	}
	s.clients++ // Reserve before upgrading so concurrent handshakes share the cap.
	return true
}
func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if r.URL.Path == "/vpn/v1/leave" {
		if r.Method != http.MethodPost {
			http.Error(w, "method not allowed", 405)
			return
		}
		var message Join
		if json.NewDecoder(http.MaxBytesReader(w, r.Body, 2048)).Decode(&message) != nil {
			http.Error(w, "invalid session", 400)
			return
		}
		s.mu.Lock()
		p := s.tokens[message.Token]
		if p != nil && p.room != nil && p.public == message.Public && p.room.code == message.Code {
			s.removeLocked(p)
			p.cancel()
		}
		s.mu.Unlock()
		w.WriteHeader(http.StatusNoContent)
		return
	}
	if r.URL.Path == "/vpn/v1/health" {
		w.Header().Set("Content-Type", "application/json")
		io.WriteString(w, `{"ok":true,"protocol":1,"subnet":"10.10.0.0/28","participants":14,"serverSubnet":"10.100.10.0/24","serverParticipants":254,"persistent":true,"relay":false}`)
		return
	}
	if r.URL.Path != "/vpn/v1/rooms" {
		http.NotFound(w, r)
		return
	}
	address, _, _ := net.SplitHostPort(r.RemoteAddr)
	// Only the loopback Caddy connection may supply its overwritten source header.
	if ip := net.ParseIP(address); ip != nil && ip.IsLoopback() {
		if forwarded := r.Header.Get("X-Relay-Client-IP"); net.ParseIP(forwarded) != nil {
			address = forwarded
		}
	}
	if !s.allowSource(address) {
		http.Error(w, "too many room attempts", 429)
		return
	}
	defer func() { s.mu.Lock(); s.clients--; s.mu.Unlock() }()
	conn, e := websocket.Accept(w, r, &websocket.AcceptOptions{OriginPatterns: []string{"rooms.chillpaiper.ru"}, CompressionMode: websocket.CompressionDisabled})
	if e != nil {
		return
	}
	defer conn.CloseNow()
	conn.SetReadLimit(64 << 10)
	ctx, cancel := context.WithTimeout(context.Background(), 12*time.Hour)
	defer cancel()
	p := &peer{conn: conn, queue: make(chan outgoing, 64), cancel: cancel, awaitWelcome: true}
	defer s.detach(p)
	initCtx, initCancel := context.WithTimeout(ctx, 10*time.Second)
	kind, data, e := conn.Read(initCtx)
	initCancel()
	if e != nil || kind != websocket.MessageText || len(data) > 4096 {
		return
	}
	var message Join
	if json.Unmarshal(data, &message) != nil {
		return
	}
	welcome, e := s.join(p, message)
	if e != nil {
		reply, _ := json.Marshal(map[string]string{"type": "error", "message": e.Error()})
		_ = conn.Write(ctx, websocket.MessageText, reply)
		return
	}
	if !enqueue(p, welcome) {
		return
	}
	s.mu.Lock()
	p.awaitWelcome = false
	if p.room != nil {
		s.broadcast(p.room)
	}
	s.mu.Unlock()
	go func() {
		defer cancel()
		for {
			select {
			case <-ctx.Done():
				return
			case out := <-p.queue:
				writeCtx, end := context.WithTimeout(ctx, 10*time.Second)
				e := conn.Write(writeCtx, out.kind, out.data)
				end()
				if e != nil {
					return
				}
			}
		}
	}()
	go keepalive.Run(ctx, 20*time.Second, 10*time.Second, conn.Ping, func(error) { cancel() })
	for {
		kind, data, e := conn.Read(ctx)
		if e != nil {
			return
		}
		if kind == websocket.MessageText {
			if string(data) == `{"type":"leave"}` {
				s.remove(p)
				return
			}
			var control Invitation
			if len(data) <= 128 && json.Unmarshal(data, &control) == nil && control.Type == "invite" && inviteID.MatchString(control.ID) {
				if s.issue(p, control.ID) {
					continue
				}
			}
			var world struct {
				Type string `json:"type"`
				Port uint16 `json:"port"`
			}
			if len(data) <= 128 && json.Unmarshal(data, &world) == nil && world.Type == "world" {
				s.mu.Lock()
				allowed := p.room != nil && p.slot == 1 && p.room.port == 0
				if allowed {
					p.room.worldPort = world.Port
					s.broadcast(p.room)
				}
				s.mu.Unlock()
				if allowed {
					continue
				}
			}
			conn.Close(websocket.StatusPolicyViolation, "unexpected control message")
			return
		}
		// Legacy launchers may send early packets before their UDP path is
		// ready. Discard these. No binary frames are ever queued for peers.
		if kind != websocket.MessageBinary || len(data) > protocol.MaxFrame {
			conn.Close(websocket.StatusPolicyViolation, "invalid control frame")
			return
		}
	}
}

// UDP registration authenticates the endpoint with a per-session key delivered
// over TLS. The secret is never sent on UDP; old counters cannot rebind a peer.
func Binding(token string, key []byte, counter uint64) ([]byte, error) {
	id, e := hex.DecodeString(token)
	if e != nil || len(id) != 16 || len(key) != 32 || counter == 0 {
		return nil, errors.New("invalid UDP binding")
	}
	packet := make([]byte, 62)
	copy(packet, []byte("CHVPN1"))
	copy(packet[6:22], id)
	binary.BigEndian.PutUint64(packet[22:30], counter)
	mac := hmac.New(sha256.New, key)
	mac.Write(packet[:30])
	copy(packet[30:], mac.Sum(nil))
	return packet, nil
}
func (s *Server) binding(packet []byte, address *net.UDPAddr) {
	if len(packet) != 62 || string(packet[:6]) != "CHVPN1" {
		return
	}
	token := hex.EncodeToString(packet[6:22])
	count := binary.BigEndian.Uint64(packet[22:30])
	if count == 0 {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	p := s.tokens[token]
	if p == nil || p.room == nil || count <= p.udpCounter {
		return
	}
	mac := hmac.New(sha256.New, p.udpKey)
	mac.Write(packet[:30])
	if !hmac.Equal(mac.Sum(nil), packet[30:]) {
		return
	}
	p.udpCounter = count
	if time.Since(p.lastBind) < time.Second {
		return
	}
	p.lastBind = time.Now()
	endpoint := address.String()
	if p.endpoint != endpoint {
		p.endpoint = endpoint
		s.broadcast(p.room)
	}
}
func (s *Server) ListenUDP(ctx context.Context, address string) error {
	a, e := net.ResolveUDPAddr("udp4", address)
	if e != nil {
		return e
	}
	udp, e := net.ListenUDP("udp4", a)
	if e != nil {
		return e
	}
	return s.ServeUDP(ctx, udp)
}

// ServeUDP serves an already bound registration socket, closed at cancellation.
func (s *Server) ServeUDP(ctx context.Context, udp *net.UDPConn) error {
	s.mu.Lock()
	s.udp = udp
	s.udpPort = udp.LocalAddr().(*net.UDPAddr).Port
	s.mu.Unlock()
	go func() { <-ctx.Done(); udp.Close() }()
	buffer := make([]byte, 256)
	for {
		n, from, e := udp.ReadFromUDP(buffer)
		if e != nil {
			return e
		}
		s.binding(buffer[:n], from)
	}
}
