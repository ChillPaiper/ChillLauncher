// Package client connects virtual LAN devices directly. The WebSocket
// carries only room coordination and is never a transport for data packets.
package client

import (
	"context"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"sync"
	"time"

	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/internal/keepalive"
	"chilllauncher/vpn/protocol"
	"github.com/coder/websocket"
)

const Endpoint = "wss://rooms.chillpaiper.ru/vpn/v1/rooms"
const OriginIP = "48.103.246.183"

type Device interface {
	Read([]byte) (int, error)
	Write([]byte) error
	Close() error
}
type Factory func(byte, uint16) (Device, error)
type Participant struct {
	Slot      byte            `json:"slot"`
	Host      bool            `json:"host"`
	Self      bool            `json:"self"`
	VirtualIP string          `json:"virtualIp"`
	Profile   *broker.Profile `json:"profile,omitempty"`
	Connected bool            `json:"connected"`
}
type Status struct {
	SignedProfile string        `json:"signedProfile,omitempty"`
	DirectOnly    bool          `json:"directOnly,omitempty"`
	State         string        `json:"state"`
	Code          string        `json:"code"`
	Mode          string        `json:"mode"`
	Participants  int           `json:"participants"`
	Members       []Participant `json:"members"`
	LocalAddress  string        `json:"localAddress"`
	VirtualIP     string        `json:"virtualIp"`
	DirectPeers   int           `json:"directPeers"`
	Transport     string        `json:"transport"`
	Path          string        `json:"path,omitempty"`
	Route         string        `json:"route,omitempty"`
	Error         string        `json:"error,omitempty"`
}
type Config struct {
	Registration       string
	Tickets            bool
	Ticket             string
	SignedProfile      string
	DirectOnly         bool
	CoordinatorTimeout time.Duration
	Invites            <-chan broker.Invitation
	OnInvite           func(broker.Invitation)
	Mode               string
	Code               string
	Port               uint16
	Profile            *broker.Profile
	DisableUDP         bool
	Factory            Factory
	OnStatus           func(Status)
}
type link struct {
	proof     string
	public    string
	offline   bool
	cipher    *protocol.Cipher
	endpoint  *net.UDPAddr
	wan       *net.UDPAddr
	local     bool
	joined    time.Time
	candidate *net.UDPAddr
	lastProbe time.Time
	direct    time.Time
}
type engine struct {
	retired        map[[32]byte]bool
	pendingTickets []roomTicket
	ticketHost     string
	pathFailure    error
	loopback       bool
	mu             sync.Mutex
	cfg            Config
	welcome        broker.Welcome
	links          map[byte]*link
	udp            *net.UDPConn
	lans           []lanNetwork
	device         Device
	privatePublic  string
	makeCipher     func([]byte, byte) (*protocol.Cipher, error)
	reconnecting   bool
	membership     []broker.Member
	ownEndpoint    netip.AddrPort
	routeStarted   time.Time
	directRoute    bool
	worldPort      uint16
	controls       chan uint16
}

func Run(ctx context.Context, cfg Config) error {
	endpoint, err := coordinatorURL(cfg.DirectOnly, DirectEndpoint)
	if err != nil {
		return err
	}
	return run(ctx, endpoint, cfg)
}

var errRegisterAgain = errors.New("coordinator lost the room lease")

func run(ctx context.Context, url string, cfg Config) error {
	for {
		err := runSession(ctx, url, cfg)
		if !errors.Is(err, errRegisterAgain) {
			return err
		}
		if ctx.Err() != nil {
			return ctx.Err()
		}
	}
}

func runSession(ctx context.Context, url string, cfg Config) error {
	persistent := cfg.Registration != "" || (cfg.DirectOnly && broker.ServerCodePattern.MatchString(cfg.Code))
	if cfg.Registration != "" {
		if cfg.Mode != "host" || !cfg.DirectOnly || cfg.Tickets {
			return errors.New("invalid room registration")
		}
		if _, err := broker.ServerCode(cfg.Registration); err != nil {
			return err
		}
	}
	ticket, err := cfg.prepareTicket()
	if err != nil {
		return err
	}
	if !protocol.ValidRoomPort(cfg.Port, cfg.Mode == "host" && cfg.DirectOnly) || cfg.Factory == nil || cfg.OnStatus == nil || (cfg.Mode != "host" && cfg.Mode != "guest") || (cfg.Mode == "guest" && !persistent && !broker.CodePattern.MatchString(cfg.Code)) {
		return errors.New("invalid room settings")
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	private, e := protocol.NewKey()
	if e != nil {
		return e
	}
	public := base64.StdEncoding.EncodeToString(private.PublicKey().Bytes())
	// The v1 broker knows only ordinary rooms. Ticket authorization and the
	// unconditional direct-only policy are enforced independently by both peers.
	message := broker.Join{DirectOnly: cfg.DirectOnly && !cfg.Tickets, Type: "join", Code: cfg.Code, Public: public, Profile: cfg.Profile}
	if ticket != nil {
		message.Profile = &broker.Profile{Provider: "offline", Nickname: ticket.proof(public)}
		clear(ticket.Key)
		ticket.Key = nil
	}
	if cfg.Mode == "host" {
		message.Type = "create"
		message.Registration = cfg.Registration
		message.Port = cfg.Port
		if !cfg.Tickets {
			message.SignedProfile = cfg.SignedProfile
		}
	}
	var route roomRoute
	conn, welcome, e := handshake(ctx, url, message, &route)
	if e != nil {
		return publicError(e)
	}
	defer func() {
		if conn != nil {
			conn.CloseNow()
		}
	}()
	defer func() {
		// Explicit leave releases the room immediately, even when its WebSocket
		// has already closed. An unplanned network loss uses the resume lease.
		if ctx.Err() == nil {
			return
		}
		route.leaveRoom(broker.Join{Code: welcome.Code, Token: welcome.Token, Public: public})
	}()
	if persistent != welcome.Permanent {
		cancel()
		return errors.New("Сервис комнат пока не поддерживает постоянные коды. Обнови координатор ChillServer.")
	}
	if !broker.CodePattern.MatchString(welcome.Code) || welcome.Slot < 1 || welcome.Slot > capacity(welcome) || len(welcome.Room) != 32 || (cfg.Mode == "host" && welcome.Slot != 1) || (cfg.Mode == "guest" && welcome.Slot == 1) {
		return errors.New("invalid room assignment")
	}
	if cfg.DirectOnly && url != Endpoint && welcome.UDPHost == "" {
		cancel()
		return errors.New("Координатор ChillServer не сообщил UDP-адрес. Проверь параметр -udp-host.")
	}
	if err := cfg.bindTicket(&welcome, ticket, true); err != nil {
		cancel()
		return err
	}
	device, e := cfg.Factory(welcome.Slot, welcome.Port)
	if e != nil {
		cancel() // Release the slot on setup failure, including a declined permission prompt.
		return e
	}
	defer device.Close()
	engine := &engine{cfg: cfg, welcome: welcome, links: map[byte]*link{}, device: device, privatePublic: public, worldPort: welcome.WorldPort, controls: make(chan uint16, 1)}
	engine.loopback = loopbackCoordinator(url)
	engine.routeStarted = time.Now()
	if ticket != nil {
		engine.ticketHost = ticket.Host
	}
	engine.makeCipher = func(bytes []byte, slot byte) (*protocol.Cipher, error) {
		return protocol.NewCipher(private, bytes, welcome.Room, welcome.Slot, slot)
	}
	if e = engine.members(welcome.Members); e != nil {
		return e
	}
	if !cfg.DisableUDP {
		engine.udp, e = engine.listenUDP()
		if e != nil {
			engine.udp = nil
		}
		if engine.udp != nil {
			defer engine.udp.Close()
		}
	}
	if engine.udp == nil {
		cancel()
		return errors.New("Не удалось создать прямое соединение. Проверь доступ к сети.")
	}
	deviceFailure := make(chan error, 1)
	go func() {
		buffer := make([]byte, protocol.MTU+1)
		for {
			n, e := device.Read(buffer)
			if e != nil {
				select {
				case deviceFailure <- e:
				default:
				}
				return
			}
			if n < 20 || n > protocol.MTU {
				continue
			}
			if cfg.DirectOnly && !translateServerTCP(buffer[:n], true) {
				continue
			}
			slot := buffer[19]
			if engine.validate(buffer[:n], welcome.Slot, slot) != nil {
				continue
			}
			_ = engine.send(ctx, slot, protocol.Data, buffer[:n])
		}
	}()
	if engine.udp != nil {
		go engine.readUDP(ctx)
		go engine.traverse(ctx)
	}
	if cfg.Mode == "host" && welcome.Port == 0 {
		go engine.discoverWorld(ctx)
	}
	ticker := time.NewTicker(time.Second)
	defer ticker.Stop()
	if cfg.Mode == "guest" {
		go engine.watchPath(ctx, cancel)
	}
	engine.status()
	connectionFailure := engine.connection(ctx, conn)
	for {
		select {
		case <-ctx.Done():
			leaveCtx, finish := context.WithTimeout(context.Background(), time.Second)
			if conn != nil {
				_ = conn.Write(leaveCtx, websocket.MessageText, []byte(`{"type":"leave"}`))
			}
			finish()
			if err := engine.pathError(); err != nil {
				return err
			}
			return ctx.Err()
		case e := <-deviceFailure:
			return e
		case e := <-connectionFailure:
			if websocket.CloseStatus(e) == websocket.StatusPolicyViolation {
				return publicError(e)
			}
			conn.CloseNow()
			engine.mu.Lock()
			engine.reconnecting = true
			engine.mu.Unlock()
			engine.status()
			resume := broker.Join{DirectOnly: message.DirectOnly, Type: "resume", Code: welcome.Code, Token: welcome.Token, Public: public}
			deadline := engine.resumeDeadline(time.Now())
			for attempt := 0; ; attempt++ {
				if ctx.Err() != nil {
					if err := engine.pathError(); err != nil {
						return err
					}
					return ctx.Err()
				}
				if cfg.Mode == "guest" && engine.pathError() != nil {
					return engine.pathError()
				}
				if !deadline.IsZero() && time.Now().After(deadline) {
					if cfg.DirectOnly {
						return errors.New("Истёк заданный срок ожидания координатора")
					}
					return errors.New("Не удалось восстановить связь с сервером комнат. Проверь интернет и войди в комнату снова. Виртуальный адрес не изменялся.")
				}
				var next broker.Welcome
				retryCtx, finishAttempt := retryContext(ctx, deadline)
				conn, next, e = handshake(retryCtx, url, resume, &route)
				finishAttempt()
				if e == nil {
					if err := cfg.bindTicket(&next, ticket, false); err != nil {
						return err
					}
					if next.Permanent != welcome.Permanent || next.Room != welcome.Room || next.Slot != welcome.Slot || next.Port != welcome.Port || next.Token != welcome.Token || next.UDPID != welcome.UDPID || next.UDPKey != welcome.UDPKey || (cfg.DirectOnly && next.SignedProfile != welcome.SignedProfile) {
						return errors.New("Сервер изменил адрес комнаты. Войди в комнату снова.")
					}
					if e = engine.members(next.Members); e != nil {
						return e
					}
					engine.mu.Lock()
					engine.reconnecting = false
					engine.worldPort = next.WorldPort
					engine.mu.Unlock()
					engine.status()
					connectionFailure = engine.connection(ctx, conn)
					break
				}
				var rejected *roomError
				if errors.As(e, &rejected) {
					if !cfg.DirectOnly {
						return publicError(e)
					}
					// If the coordinator restarted with no room state, keep
					// established links alive until players leave. Then get
					// a fresh lease and keys under the same permanent code.
					if cfg.Registration != "" && rejected.message == "room session expired" && !engine.playing() {
						return errRegisterAgain
					}
				}
				pause := time.Second * time.Duration(1+min(attempt, 4))
				if !deadline.IsZero() {
					pause = min(pause, time.Until(deadline))
				}
				if cfg.DirectOnly {
					engine.status()
				}
				select {
				case <-ctx.Done():
					if err := engine.pathError(); err != nil {
						return err
					}
					return ctx.Err()
				case <-time.After(pause):
				}
			}
		case <-ticker.C:
			engine.status()
		}
	}
}

func (e *engine) playing() bool {
	e.mu.Lock()
	defer e.mu.Unlock()
	for _, p := range e.links {
		if directNow(p) {
			return true
		}
	}
	return false
}

func capacity(w broker.Welcome) byte {
	if w.Permanent {
		return protocol.Participants
	}
	return protocol.LegacyParticipants
}

type roomError struct{ message string }

func (e *roomError) Error() string { return e.message }
func publicError(e error) error {
	var failure *roomError
	if errors.As(e, &failure) {
		switch failure.message {
		case "invite invalid or host unavailable":
			return errors.New("Сервер выключен или код комнаты недействителен.")
		case "missing udp id":
			return errors.New("Обнови координатор комнат. Нужна поддержка отдельного идентификатора UDP.")
		case "invalid room port":
			return errors.New("Для мира выбери порт 1024–65535, кроме 3389, 5985 и 5986.")
		case "server room already active":
			return errors.New("Комната этого сервера уже запущена.")
		case "direct-only mode mismatch":
			return errors.New("Для ChillServer требуется обновлённый лаунчер и код CS-…")
		case "room not found", "room session expired":
			return errors.New("Комната закрыта или время восстановления истекло. Попроси хозяина создать комнату снова.")
		case "room is full":
			return errors.New("В комнате нет свободных мест.")
		case "room capacity reached", "unable to allocate room code":
			return errors.New("Сервер комнат заполнен. Попробуй создать комнату позже.")
		case "invalid room nickname", "invalid account provider", "invalid room avatar", "invalid room avatar size":
			return errors.New("Сервис комнат отклонил профиль. Проверь ник и скин аккаунта.")
		default:
			return errors.New("Сервис комнат отклонил запрос. Проверь версию лаунчера и код комнаты.")
		}
	}
	return networkError(e)
}
func handshake(ctx context.Context, endpoint string, message broker.Join, route *roomRoute) (*websocket.Conn, broker.Welcome, error) {
	dialCtx, done := context.WithTimeout(ctx, 12*time.Second)
	defer done()
	conn, err := route.connect(dialCtx, routesFor(endpoint))
	if err != nil {
		return nil, broker.Welcome{}, err
	}
	conn.SetReadLimit(64 << 10)
	message.SplitUDP = true
	data, _ := json.Marshal(message)
	if err = conn.Write(dialCtx, websocket.MessageText, data); err == nil {
		var kind websocket.MessageType
		kind, data, err = conn.Read(dialCtx)
		if err == nil && kind != websocket.MessageText {
			err = errors.New("invalid room handshake")
		}
	}
	var welcome broker.Welcome
	if err == nil && (json.Unmarshal(data, &welcome) != nil || welcome.Type != "welcome") {
		var failure struct {
			Message string `json:"message"`
		}
		_ = json.Unmarshal(data, &failure)
		err = &roomError{failure.Message}
	}
	if err != nil {
		conn.CloseNow()
		return nil, welcome, err
	}
	// Do not downgrade to placing a control credential in a UDP frame.
	udpID, udpErr := hex.DecodeString(welcome.UDPID)
	token, tokenErr := hex.DecodeString(welcome.Token)
	if udpErr != nil || tokenErr != nil || len(udpID) != 16 || len(token) != 16 || [16]byte(token) == [16]byte(udpID) {
		// Release the lease on an old broker instead of leaving a stale room.
		conn.Write(dialCtx, websocket.MessageText, []byte(`{"type":"leave"}`))
		conn.CloseNow()
		return nil, broker.Welcome{}, &roomError{"missing udp id"}
	}
	if !protocol.ValidRoomPort(welcome.Port, welcome.DirectOnly) || !protocol.ValidRoomPort(welcome.WorldPort, false) || (welcome.Port != 0 && welcome.WorldPort != 0) || (message.Type == "create" && welcome.Port != message.Port) {
		conn.CloseNow()
		return nil, broker.Welcome{}, &roomError{"invalid room port"}
	}
	if message.DirectOnly != welcome.DirectOnly {
		conn.CloseNow()
		return nil, broker.Welcome{}, &roomError{"direct-only mode mismatch"}
	}
	return conn, welcome, nil
}
func (e *engine) connection(ctx context.Context, conn *websocket.Conn) <-chan error {
	linkCtx, cancel := context.WithCancel(ctx)
	failure := make(chan error, 1)
	report := func(err error) {
		select {
		case failure <- err:
		default:
		}
		cancel()
		conn.CloseNow()
	}
	go func() {
		for {
			kind, data, err := conn.Read(linkCtx)
			if err != nil {
				report(err)
				return
			}
			if kind == websocket.MessageBinary {
				continue
			}
			if e.cfg.DirectOnly && !e.cfg.Tickets && e.cfg.Mode == "host" && e.cfg.OnInvite != nil {
				var reply broker.Invitation
				if json.Unmarshal(data, &reply) == nil && reply.Type == "invite" {
					e.cfg.OnInvite(reply)
					continue
				}
			}
			var update broker.Update
			if json.Unmarshal(data, &update) != nil || update.Type != "members" || !protocol.ValidRoomPort(update.WorldPort, false) || (update.WorldPort != 0 && e.welcome.Port != 0) {
				report(errors.New("invalid coordinator update"))
				return
			}
			e.mu.Lock()
			e.worldPort = update.WorldPort
			e.mu.Unlock()
			if err = e.updateMembers(update.Members, update.LeftSlot); err != nil {
				report(err)
				return
			}
		}
	}()
	go func() {
		for {
			select {
			case <-linkCtx.Done():
				return
			case request, ok := <-e.cfg.Invites:
				if !ok {
					report(errors.New("invite channel closed"))
					return
				}
				if !e.cfg.DirectOnly || e.cfg.Mode != "host" {
					continue
				}
				if e.cfg.Tickets {
					// Confirm that the broker is still reachable before offering a ticket.
					pingCtx, finish := context.WithTimeout(linkCtx, 4*time.Second)
					err := conn.Ping(pingCtx)
					finish()
					if err != nil {
						report(err)
						return
					}
					if e.cfg.OnInvite != nil && linkCtx.Err() == nil {
						e.cfg.OnInvite(e.issueTicket(request.ID))
					}
					continue
				}
				writeCtx, done := context.WithTimeout(linkCtx, 10*time.Second)
				data, _ := json.Marshal(broker.Invitation{Type: "invite", ID: request.ID})
				err := conn.Write(writeCtx, websocket.MessageText, data)
				done()
				if err != nil {
					report(err)
					return
				}
			case port := <-e.controls:
				writeCtx, done := context.WithTimeout(linkCtx, 10*time.Second)
				data, _ := json.Marshal(map[string]any{"type": "world", "port": port})
				err := conn.Write(writeCtx, websocket.MessageText, data)
				done()
				if err != nil {
					report(err)
					return
				}
			}
		}
	}()
	go keepalive.Run(linkCtx, 15*time.Second, 8*time.Second, conn.Ping, report)
	return failure
}
func (e *engine) members(members []broker.Member) error {
	return e.updateMembers(members, 0)
}
func (e *engine) updateMembers(members []broker.Member, left byte) error {
	if len(members) < 1 || len(members) > int(capacity(e.welcome)) {
		return errors.New("invalid member count")
	}
	e.mu.Lock()
	defer e.mu.Unlock()
	next := map[byte]*link{}
	visible := make([]broker.Member, 0, len(members))
	seen := map[byte]bool{}
	own := false
	var observed netip.AddrPort
	host := false
	for _, member := range members {
		if member.Slot < 1 || member.Slot > capacity(e.welcome) || seen[member.Slot] {
			return errors.New("invalid member identity")
		}
		seen[member.Slot] = true
		if err := broker.ValidateProfile(member.Profile); err != nil {
			return err
		}
		key, err := protocol.ParsePublic(member.Public)
		if err != nil {
			return errors.New("invalid peer public key")
		}
		if member.Slot == 1 {
			if e.cfg.Tickets && e.cfg.Mode == "guest" && member.Public != e.ticketHost {
				return errTicket
			}
			host = true
		}
		if member.Slot == e.welcome.Slot {
			if member.Public != e.privatePublic {
				return errors.New("coordinator changed our identity")
			}
			own = true
			observed, _ = netip.ParseAddrPort(member.Endpoint)
			visible = append(visible, member)
			continue
		}
		if e.cfg.DirectOnly && e.cfg.Mode == "guest" && member.Slot != 1 {
			continue
		}
		if e.cfg.Tickets && e.cfg.Mode == "host" && !e.admitGuest(member) {
			continue
		}
		if e.retired[key] {
			continue
		}
		peer := e.links[member.Slot]
		if peer == nil || peer.public != member.Public {
			cipher, err := e.makeCipher(key[:], member.Slot)
			if err != nil {
				return err
			}
			peer = &link{public: member.Public, cipher: cipher, joined: time.Now()}
			if e.cfg.Tickets && e.cfg.Mode == "host" {
				peer.proof = member.Profile.Nickname
			}
		}
		peer.offline = !member.Connected
		if member.Endpoint != "" {
			address, err := netip.ParseAddrPort(member.Endpoint)
			if err != nil || address.Port() < 1 || !e.validEndpoint(address.Addr()) {
				return errors.New("invalid peer endpoint")
			}
			addr := net.UDPAddrFromAddrPort(address)
			peer.wan = addr
			// The coordinator may see a different port than the one the peer
			// uses to reach us. Never discard a live authenticated path on a roster update.
			if !directNow(peer) {
				peer.endpoint = addr
				peer.local = false
			}
		}
		next[member.Slot] = peer
		visible = append(visible, member)
	}
	if !own || !host {
		return errors.New("room membership incomplete")
	}
	// Брокер может забыть слот после истечения аренды, пока прямой трафик продолжает ходить.
	// Держим только уже проверенные пары. Смена открытого ключа всегда меняет cipher.
	if e.cfg.DirectOnly {
		for slot, p := range e.links {
			if next[slot] == nil && slot != left && directNow(p) {
				p.offline = true
				// The v1 lease is gone. Keep this authenticated UDP link alive
				// without letting a copied proof re-bind its vacated slot.
				if e.cfg.Tickets {
					p.proof = ""
				}
				next[slot] = p
			}
		}
	}
	// A peer that reconnects with its lease retains the existing link.
	// Once discarded, its session key must never be treated as a fresh link.
	for slot, old := range e.links {
		if next[slot] == old {
			continue
		}
		if key, err := protocol.ParsePublic(old.public); err == nil {
			if len(e.retired) >= 8192 {
				return errors.New("room key history full, reconnect")
			}
			if e.retired == nil {
				e.retired = make(map[[32]byte]bool)
			}
			e.retired[key] = true
		}
	}
	e.ownEndpoint = observed
	e.links = next
	if e.cfg.Tickets {
		for i := range visible {
			visible[i].Profile = nil
		}
		e.membership = visible
	} else {
		e.membership = append([]broker.Member(nil), members...)
	}
	return nil
}
func (e *engine) status() {
	e.mu.Lock()
	direct := 0
	for _, p := range e.links {
		if time.Since(p.direct) < 7*time.Second {
			direct++
		}
	}
	transport := "probing"
	if e.cfg.Mode == "guest" {
		if p := e.links[1]; p != nil && time.Since(p.direct) < 7*time.Second {
			transport = "direct"
		}
	} else if len(e.links) > 0 && direct == len(e.links) {
		transport = "direct"
	} else if direct > 0 {
		transport = "mixed"
	}
	address := ""
	port := e.worldPort
	if e.welcome.Port != 0 {
		port = e.welcome.Port
	}
	if port != 0 {
		address = fmt.Sprintf("%s:%d", e.virtualIP(1), port)
	}
	people := make([]Participant, 0, len(e.membership))
	for _, member := range e.membership {
		person := Participant{Slot: member.Slot, Host: member.Slot == 1, Self: member.Slot == e.welcome.Slot, VirtualIP: e.virtualIP(member.Slot), Profile: member.Profile, Connected: member.Connected}
		people = append(people, person)
	}
	value := Status{State: "connected", Code: e.welcome.Code, Mode: e.cfg.Mode, Participants: len(people), Members: people, LocalAddress: address, VirtualIP: e.virtualIP(e.welcome.Slot), DirectPeers: direct, Transport: transport}
	if e.cfg.DirectOnly {
		value.DirectOnly = true
		if e.cfg.Mode == "guest" {
			if !e.welcome.Permanent {
				value.Code = e.cfg.Code
			}
			if transport == "direct" {
				value.SignedProfile = e.welcome.SignedProfile
			}
		}
		if transport != "direct" {
			value.Transport = "probing"
		}
	}
	if e.cfg.Mode == "host" {
		value.Route = e.routeStatus()
	}
	if p := e.links[1]; p != nil && p.local && directNow(p) {
		value.Path = "lan"
	}
	if e.cfg.Mode == "guest" && transport != "direct" {
		value.State = "connecting"
		value.LocalAddress = ""
	}
	if e.cfg.Tickets {
		value.Code = ticketStatusCode
	}
	if e.reconnecting {
		value.State = "reconnecting"
	}
	e.mu.Unlock()
	e.cfg.OnStatus(value)
}
func (e *engine) send(ctx context.Context, slot, kind byte, payload []byte) error {
	e.mu.Lock()
	p := e.links[slot]
	if p == nil {
		e.mu.Unlock()
		return errors.New("room peer absent")
	}
	addr := p.endpoint
	direct := directNow(p)
	if (e.reconnecting || p.offline) && !direct {
		e.mu.Unlock()
		return errors.New("new UDP path requires coordinator")
	}
	e.mu.Unlock()
	bytes, err := p.cipher.Seal(kind, payload)
	if err != nil {
		return err
	}
	if e.udp == nil || addr == nil || (!direct && kind == protocol.Data) {
		return errors.New("direct UDP unavailable")
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	_, err = e.udp.WriteToUDP(bytes, addr)
	return err
}
func (e *engine) receive(bytes []byte, from *net.UDPAddr) error {
	src, dst, kind, _, err := protocol.Header(bytes)
	if err != nil || dst != e.welcome.Slot {
		return errors.New("packet for another peer")
	}
	e.mu.Lock()
	p := e.links[src]
	allowed := e.allowedSource(p, src, kind, from)
	e.mu.Unlock()
	if !allowed {
		return errors.New("unexpected UDP source")
	}
	kind, payload, err := p.cipher.Open(bytes)
	if err != nil {
		return err
	}
	e.mu.Lock()
	if e.links[src] != p || !e.allowedSource(p, src, kind, from) {
		e.mu.Unlock()
		return errors.New("UDP path changed")
	}
	switch kind {
	case protocol.Probe:
		// Learn the source only after checking the peer's authenticated probe.
		// Challenge it by unicast before accepting data, including after a rebind.
		challenge := !sameAddress(p.endpoint, from) && !sameAddress(p.wan, from) &&
			(!sameAddress(p.candidate, from) || time.Since(p.lastProbe) > time.Second)
		if challenge {
			p.candidate = from
			p.lastProbe = time.Now()
		}
		e.mu.Unlock()
		if challenge {
			e.control(p, protocol.Probe, from)
		}
		e.control(p, protocol.Ack, from)
		return nil
	case protocol.Ack:
		// A public reply must not displace a healthy LAN connection.
		local := e.localPeer(src, from)
		if sameAddress(p.endpoint, from) || !directNow(p) || local || (!p.local && sameAddress(p.candidate, from)) {
			p.endpoint = from
			p.local = local
			p.direct = time.Now()
		}
		e.mu.Unlock()
		return nil
	default:
		p.direct = time.Now()
		e.mu.Unlock()
		if err = e.validate(payload, src, dst); err != nil {
			return err
		}
		if e.cfg.DirectOnly && !translateServerTCP(payload, false) {
			return errors.New("invalid server packet")
		}
		return e.device.Write(payload)
	}
}
func (e *engine) readUDP(ctx context.Context) {
	buffer := make([]byte, protocol.MaxFrame+1)
	for {
		_ = e.udp.SetReadDeadline(time.Now().Add(time.Second))
		n, from, err := e.udp.ReadFromUDP(buffer)
		if ctx.Err() != nil || errors.Is(err, net.ErrClosed) {
			return
		}
		if err == nil {
			_ = e.receive(buffer[:n], from)
		}
	}
}
func (e *engine) traverse(ctx context.Context) {
	// An unavailable UDP binding must not stop authenticated LAN discovery.
	key, keyErr := base64.StdEncoding.DecodeString(e.welcome.UDPKey)
	host := e.welcome.UDPHost
	if host == "" {
		host = OriginIP
	}
	address, addrErr := netip.ParseAddr(host)
	port := e.welcome.UDPPort
	var coordinator *net.UDPAddr
	if keyErr == nil && addrErr == nil && e.validEndpoint(address) && !address.IsPrivate() && port > 0 && port <= 65535 {
		coordinator = net.UDPAddrFromAddrPort(netip.AddrPortFrom(address, uint16(port)))
	}
	ticker := time.NewTicker(2 * time.Second)
	defer ticker.Stop()
	counter := uint64(0)
	for {
		if coordinator != nil {
			if (counter >= 1 && counter <= 3) || (counter > 0 && counter%15 == 0) {
				e.mu.Lock()
				observed := e.ownEndpoint.Addr()
				adjust := e.cfg.Mode == "host" && !e.directRoute && !e.loopback && !e.reconnecting &&
					host == OriginIP
				e.mu.Unlock()
				if adjust && observed.Is4() && (observed.IsPrivate() || sharedSpace.Contains(observed)) && useRoomGateway(e.udp, observed) {
					e.mu.Lock()
					e.directRoute = true
					e.mu.Unlock()
				}
			}
			counter++
			if bind, err := broker.Binding(e.welcome.UDPID, key, counter); err == nil {
				_, _ = e.udp.WriteToUDP(bind, coordinator)
			}
		}
		e.mu.Lock()
		slots := make([]byte, 0, len(e.links))
		for slot := range e.links {
			slots = append(slots, slot)
		}
		e.mu.Unlock()
		for _, slot := range slots {
			e.probePeer(ctx, slot)
		}
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
	}
}
