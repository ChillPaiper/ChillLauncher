// Package client connects a room-only adapter to direct UDP peers, with a TLS
// WebSocket relay when UDP traversal is unavailable. No internet traffic enters it.
package client

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"sync"
	"time"

	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/protocol"
	"github.com/coder/websocket"
)

const Endpoint = "wss://rooms.chillpaiper.ru/vpn/v1/rooms"
const OriginIP = "185.236.24.82"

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
	State        string        `json:"state"`
	Code         string        `json:"code"`
	Mode         string        `json:"mode"`
	Participants int           `json:"participants"`
	Members      []Participant `json:"members"`
	LocalAddress string        `json:"localAddress"`
	VirtualIP    string        `json:"virtualIp"`
	DirectPeers  int           `json:"directPeers"`
	Transport    string        `json:"transport"`
	Error        string        `json:"error,omitempty"`
}
type Config struct {
	Mode       string
	Code       string
	Port       uint16
	Profile    *broker.Profile
	DisableUDP bool
	Factory    Factory
	OnStatus   func(Status)
}
type link struct {
	public   string
	cipher   *protocol.Cipher
	endpoint *net.UDPAddr
	direct   time.Time
}
type engine struct {
	mu            sync.Mutex
	cfg           Config
	welcome       broker.Welcome
	links         map[byte]*link
	udp           *net.UDPConn
	device        Device
	relay         chan []byte
	privatePublic string
	makeCipher    func([]byte, byte) (*protocol.Cipher, error)
	reconnecting  bool
	membership    []broker.Member
	worldPort     uint16
	controls      chan uint16
}

func Run(ctx context.Context, cfg Config) error { return run(ctx, Endpoint, cfg) }
func run(ctx context.Context, url string, cfg Config) error {
	if cfg.Factory == nil || cfg.OnStatus == nil || (cfg.Mode != "host" && cfg.Mode != "guest") || (cfg.Mode == "guest" && !broker.CodePattern.MatchString(cfg.Code)) {
		return errors.New("invalid room settings")
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	private, e := protocol.NewKey()
	if e != nil {
		return e
	}
	public := base64.StdEncoding.EncodeToString(private.PublicKey().Bytes())
	message := broker.Join{Type: "join", Code: cfg.Code, Public: public, Profile: cfg.Profile}
	if cfg.Mode == "host" {
		message.Type = "create"
		message.Port = cfg.Port
	}
	conn, welcome, e := handshake(ctx, url, message, true)
	if e != nil && ctx.Err() == nil {
		var rejected *roomError
		if !errors.As(e, &rejected) {
			conn, welcome, e = handshake(ctx, url, message, false)
		}
	}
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
		leaveRoom(url, broker.Join{Code: welcome.Code, Token: welcome.Token, Public: public})
	}()
	if !broker.CodePattern.MatchString(welcome.Code) || welcome.Slot < 1 || welcome.Slot > 14 || len(welcome.Room) != 32 || (cfg.Mode == "host" && welcome.Slot != 1) || (cfg.Mode == "guest" && welcome.Slot == 1) {
		return errors.New("invalid room assignment")
	}
	device, e := cfg.Factory(welcome.Slot, welcome.Port)
	if e != nil {
		return e
	}
	defer device.Close()
	engine := &engine{cfg: cfg, welcome: welcome, links: map[byte]*link{}, device: device, relay: make(chan []byte, 128), privatePublic: public, worldPort: welcome.WorldPort, controls: make(chan uint16, 1)}
	engine.makeCipher = func(bytes []byte, slot byte) (*protocol.Cipher, error) {
		return protocol.NewCipher(private, bytes, welcome.Room, welcome.Slot, slot)
	}
	if e = engine.members(welcome.Members); e != nil {
		return e
	}
	if !cfg.DisableUDP {
		engine.udp, e = net.ListenUDP("udp4", &net.UDPAddr{})
		if e != nil {
			engine.udp = nil
		}
		if engine.udp != nil {
			defer engine.udp.Close()
		}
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
			slot := buffer[19]
			if protocol.ValidateIP(buffer[:n], welcome.Slot, slot, welcome.Port) != nil {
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
	engine.status()
	connectionFailure := engine.connection(ctx, conn)
	origin := true
	for {
		select {
		case <-ctx.Done():
			leaveCtx, finish := context.WithTimeout(context.Background(), time.Second)
			if conn != nil {
				_ = conn.Write(leaveCtx, websocket.MessageText, []byte(`{"type":"leave"}`))
			}
			finish()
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
			resume := broker.Join{Type: "resume", Code: welcome.Code, Token: welcome.Token, Public: public}
			deadline := time.Now().Add(70 * time.Second)
			for attempt := 0; ; attempt++ {
				if ctx.Err() != nil {
					return ctx.Err()
				}
				if time.Now().After(deadline) {
					return errors.New("Не удалось восстановить связь с сервером комнат. Проверь интернет и войди в комнату снова. Виртуальный адрес не изменялся.")
				}
				// Alternate a direct TLS connection to our VPS and the normal DNS path.
				// Both verify the certificate for rooms.chillpaiper.ru.
				origin = !origin
				var next broker.Welcome
				conn, next, e = handshake(ctx, url, resume, origin)
				if e == nil {
					if next.Room != welcome.Room || next.Slot != welcome.Slot || next.Port != welcome.Port || next.Token != welcome.Token || next.UDPKey != welcome.UDPKey {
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
					return publicError(e)
				}
				pause := time.Second * time.Duration(1+min(attempt, 4))
				select {
				case <-ctx.Done():
					return ctx.Err()
				case <-time.After(pause):
				}
			}
		case <-ticker.C:
			engine.status()
		}
	}
}

type roomError struct{ message string }

func originClient() *http.Client {
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.Proxy = nil
	transport.ForceAttemptHTTP2 = false
	transport.DialContext = func(ctx context.Context, network, address string) (net.Conn, error) {
		host, port, err := net.SplitHostPort(address)
		if err != nil || host != "rooms.chillpaiper.ru" || port != "443" {
			return nil, errors.New("unexpected room origin")
		}
		return (&net.Dialer{Timeout: 8 * time.Second, KeepAlive: 15 * time.Second}).DialContext(ctx, network, net.JoinHostPort(OriginIP, port))
	}
	return &http.Client{Transport: transport}
}
func leaveRoom(endpoint string, message broker.Join) {
	parsed, err := url.Parse(endpoint)
	if err != nil || parsed.Hostname() != "rooms.chillpaiper.ru" {
		return
	}
	parsed.Scheme, parsed.Path = "https", "/vpn/v1/leave"
	data, _ := json.Marshal(message)
	ctx, done := context.WithTimeout(context.Background(), 5*time.Second)
	defer done()
	client := originClient()
	defer client.CloseIdleConnections()
	for _, transport := range []*http.Client{client, http.DefaultClient} {
		request, _ := http.NewRequestWithContext(ctx, http.MethodPost, parsed.String(), bytes.NewReader(data))
		request.Header.Set("Content-Type", "application/json")
		response, err := transport.Do(request)
		if response != nil {
			response.Body.Close()
			if response.StatusCode == http.StatusNoContent {
				return
			}
		}
		if err == nil {
			return
		}
	}
}

func (e *roomError) Error() string { return e.message }
func publicError(e error) error {
	var failure *roomError
	if errors.As(e, &failure) {
		switch failure.message {
		case "room not found", "room session expired":
			return errors.New("Комната закрыта или время восстановления истекло. Попроси хозяина создать комнату снова.")
		case "room is full":
			return errors.New("В комнате уже 14 участников.")
		}
	}
	return errors.New("Нет связи с сервером комнат. Проверь интернет и попробуй ещё раз. Это соединение сервиса по HTTPS, порт Minecraft не изменялся.")
}
func handshake(ctx context.Context, endpoint string, message broker.Join, origin bool) (*websocket.Conn, broker.Welcome, error) {
	dialCtx, done := context.WithTimeout(ctx, 12*time.Second)
	defer done()
	var options *websocket.DialOptions
	parsed, _ := url.Parse(endpoint)
	if parsed != nil && parsed.Hostname() == "rooms.chillpaiper.ru" && origin {
		client := originClient()
		defer client.CloseIdleConnections()
		options = &websocket.DialOptions{HTTPClient: client}
	}
	conn, response, err := websocket.Dial(dialCtx, endpoint, options)
	if response != nil && response.Body != nil {
		response.Body.Close()
	}
	if err != nil {
		return nil, broker.Welcome{}, err
	}
	conn.SetReadLimit(64 << 10)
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
				_ = e.receive(data, false)
				continue
			}
			var update broker.Update
			if json.Unmarshal(data, &update) != nil || update.Type != "members" {
				report(errors.New("invalid coordinator update"))
				return
			}
			e.mu.Lock()
			e.worldPort = update.WorldPort
			e.mu.Unlock()
			if err = e.members(update.Members); err != nil {
				report(err)
				return
			}
		}
	}()
	go func() {
		ticker := time.NewTicker(15 * time.Second)
		defer ticker.Stop()
		for {
			select {
			case <-linkCtx.Done():
				return
			case port := <-e.controls:
				writeCtx, done := context.WithTimeout(linkCtx, 10*time.Second)
				data, _ := json.Marshal(map[string]any{"type": "world", "port": port})
				err := conn.Write(writeCtx, websocket.MessageText, data)
				done()
				if err != nil {
					report(err)
					return
				}
			case data := <-e.relay:
				writeCtx, done := context.WithTimeout(linkCtx, 10*time.Second)
				err := conn.Write(writeCtx, websocket.MessageBinary, data)
				done()
				if err != nil {
					report(err)
					return
				}
			case <-ticker.C:
				pingCtx, done := context.WithTimeout(linkCtx, 8*time.Second)
				err := conn.Ping(pingCtx)
				done()
				if err != nil {
					report(err)
					return
				}
			}
		}
	}()
	return failure
}
func (e *engine) members(members []broker.Member) error {
	if len(members) < 1 || len(members) > 14 {
		return errors.New("invalid member count")
	}
	e.mu.Lock()
	defer e.mu.Unlock()
	next := map[byte]*link{}
	seen := map[byte]bool{}
	own := false
	host := false
	for _, member := range members {
		if member.Slot < 1 || member.Slot > 14 || seen[member.Slot] {
			return errors.New("invalid member identity")
		}
		seen[member.Slot] = true
		if err := broker.ValidateProfile(member.Profile); err != nil {
			return err
		}
		key, err := base64.StdEncoding.DecodeString(member.Public)
		if err != nil || len(key) != 32 {
			return errors.New("invalid peer public key")
		}
		if member.Slot == 1 {
			host = true
		}
		if member.Slot == e.welcome.Slot {
			if member.Public != e.privatePublic {
				return errors.New("coordinator changed our identity")
			}
			own = true
			continue
		}
		peer := e.links[member.Slot]
		if peer == nil || peer.public != member.Public {
			cipher, err := e.makeCipher(key, member.Slot)
			if err != nil {
				return err
			}
			peer = &link{public: member.Public, cipher: cipher}
		}
		if member.Endpoint != "" {
			address, err := netip.ParseAddrPort(member.Endpoint)
			if err != nil || address.Port() < 1 || !address.Addr().Is4() || !address.Addr().IsGlobalUnicast() || address.Addr().IsLoopback() {
				return errors.New("invalid peer endpoint")
			}
			addr := net.UDPAddrFromAddrPort(address)
			if peer.endpoint == nil || peer.endpoint.String() != addr.String() {
				peer.direct = time.Time{}
			}
			peer.endpoint = addr
		}
		next[member.Slot] = peer
	}
	if !own || !host {
		return errors.New("room membership incomplete")
	}
	e.links = next
	e.membership = append([]broker.Member(nil), members...)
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
	transport := "relay"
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
		address = fmt.Sprintf("10.10.0.1:%d", port)
	}
	people := make([]Participant, 0, len(e.membership))
	for _, member := range e.membership {
		person := Participant{Slot: member.Slot, Host: member.Slot == 1, Self: member.Slot == e.welcome.Slot, VirtualIP: fmt.Sprintf("10.10.0.%d", member.Slot), Profile: member.Profile, Connected: member.Connected}
		people = append(people, person)
	}
	value := Status{State: "connected", Code: e.welcome.Code, Mode: e.cfg.Mode, Participants: len(people), Members: people, LocalAddress: address, VirtualIP: fmt.Sprintf("10.10.0.%d", e.welcome.Slot), DirectPeers: direct, Transport: transport}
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
	direct := time.Since(p.direct) < 7*time.Second
	e.mu.Unlock()
	bytes, err := p.cipher.Seal(kind, payload)
	if err != nil {
		return err
	}
	if e.udp != nil && addr != nil && (direct || kind != protocol.Data) {
		if _, err = e.udp.WriteToUDP(bytes, addr); err == nil && (direct || kind != protocol.Data) {
			return nil
		}
	}
	select {
	case e.relay <- bytes:
		return nil
	case <-ctx.Done():
		return ctx.Err()
	default:
		return errors.New("relay queue is full")
	}
}
func (e *engine) receive(bytes []byte, direct bool) error {
	src, dst, _, _, err := protocol.Header(bytes)
	if err != nil || dst != e.welcome.Slot {
		return errors.New("packet for another peer")
	}
	e.mu.Lock()
	p := e.links[src]
	e.mu.Unlock()
	if p == nil {
		return errors.New("unknown packet peer")
	}
	kind, payload, err := p.cipher.Open(bytes)
	if err != nil {
		return err
	}
	e.mu.Lock()
	if e.links[src] != p {
		e.mu.Unlock()
		return errors.New("peer has left the room")
	}
	addr := p.endpoint
	if direct && kind != protocol.Probe {
		p.direct = time.Now()
	}
	e.mu.Unlock()
	if kind == protocol.Probe {
		if direct && addr != nil {
			_, _ = e.udp.WriteToUDP(mustSeal(p.cipher, protocol.Ack), addr)
		}
		return nil
	}
	if kind == protocol.Ack {
		return nil
	}
	if err = protocol.ValidateIP(payload, src, dst, e.welcome.Port); err != nil {
		return err
	}
	return e.device.Write(payload)
}
func mustSeal(c *protocol.Cipher, kind byte) []byte { bytes, _ := c.Seal(kind, nil); return bytes }
func (e *engine) readUDP(ctx context.Context) {
	buffer := make([]byte, protocol.MaxFrame+1)
	for {
		_ = e.udp.SetReadDeadline(time.Now().Add(time.Second))
		n, from, err := e.udp.ReadFromUDP(buffer)
		if ctx.Err() != nil {
			return
		}
		if err != nil {
			continue
		}
		src, _, _, _, err := protocol.Header(buffer[:n])
		if err != nil {
			continue
		}
		e.mu.Lock()
		peer := e.links[src]
		known := peer != nil && peer.endpoint != nil && peer.endpoint.String() == from.String()
		e.mu.Unlock()
		if known {
			_ = e.receive(buffer[:n], true)
		}
	}
}
func (e *engine) traverse(ctx context.Context) {
	key, err := base64.StdEncoding.DecodeString(e.welcome.UDPKey)
	if err != nil {
		return
	}
	host := e.welcome.UDPHost
	if host == "" {
		host = OriginIP
	}
	// The coordinator is a public IP, never the Cloudflare HTTP proxy.
	address, err := netip.ParseAddr(host)
	if err != nil || !address.Is4() || !address.IsGlobalUnicast() || address.IsPrivate() {
		return
	}
	coordinator, err := net.ResolveUDPAddr("udp4", net.JoinHostPort(host, fmt.Sprint(e.welcome.UDPPort)))
	if err != nil {
		return
	}
	ticker := time.NewTicker(2 * time.Second)
	defer ticker.Stop()
	counter := uint64(0)
	for {
		counter++
		bind, err := broker.Binding(e.welcome.Token, key, counter)
		if err != nil {
			return
		}
		_, _ = e.udp.WriteToUDP(bind, coordinator)
		e.mu.Lock()
		slots := make([]byte, 0, len(e.links))
		for slot := range e.links {
			slots = append(slots, slot)
		}
		e.mu.Unlock()
		for _, slot := range slots {
			_ = e.send(ctx, slot, protocol.Probe, nil)
		}
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
	}
}
