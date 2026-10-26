// Package wisp is a WISP v1 relay for the launcher's GUST download mode:
// https://github.com/MercuryWorkshop/wisp-protocol/blob/v1/protocol.md
//
// It only opens TCP connections to the official Minecraft download hosts on
// port 443. The launcher speaks TLS to those hosts through the tunnel, so the
// relay carries encrypted bytes and cannot be used as an open proxy.
package wisp

import (
	"context"
	"encoding/binary"
	"errors"
	"io"
	"net"
	"net/http"
	"strconv"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/coder/websocket"
)

const (
	packetConnect  = 0x01
	packetData     = 0x02
	packetContinue = 0x03
	packetClose    = 0x04

	streamTCP = 0x01

	closeVoluntary    = 0x02
	closeNetworkError = 0x03
	closeInvalid      = 0x41
	closeUnreachable  = 0x42
	closeBlocked      = 0x48
	closeThrottled    = 0x49
)

// DefaultHosts mirrors UPSTREAM_HOSTS in src-tauri/src/version/transport.rs.
var DefaultHosts = []string{
	"launchermeta.mojang.com", "piston-meta.mojang.com", "piston-data.mojang.com",
	"launcher.mojang.com", "libraries.minecraft.net", "resources.download.minecraft.net",
	"meta.fabricmc.net", "maven.fabricmc.net", "maven.neoforged.net",
	"maven.minecraftforge.net", "files.minecraftforge.net", "optifine.net",
}

type Server struct {
	Hosts       map[string]bool
	Port        uint16
	Buffer      uint32        // DATA packets a client may send before the next CONTINUE
	MaxStreams  int           // per WebSocket; the launcher opens one stream per socket
	PerSource   int           // concurrent WebSockets per client address
	MaxClients  int           // concurrent WebSockets in total
	IdleTimeout time.Duration // no bytes in either direction
	MaxSession  time.Duration
	// Dial opens upstream connections. Tests replace it; the default refuses
	// anything that does not resolve to a public address.
	Dial func(ctx context.Context, address string) (net.Conn, error)

	mu      sync.Mutex
	sources map[string]int
	clients int
}

func New() *Server {
	hosts := make(map[string]bool, len(DefaultHosts))
	for _, host := range DefaultHosts {
		hosts[host] = true
	}
	dialer := &net.Dialer{Timeout: 10 * time.Second, Control: publicOnly}
	return &Server{
		Hosts: hosts, Port: 443, Buffer: 128, MaxStreams: 8, PerSource: 32, MaxClients: 512,
		IdleTimeout: 2 * time.Minute, MaxSession: time.Hour,
		Dial: func(ctx context.Context, address string) (net.Conn, error) {
			return dialer.DialContext(ctx, "tcp", address)
		},
		sources: map[string]int{},
	}
}

// publicOnly runs after DNS resolution, so a hostname that resolves to a
// private, loopback or link-local address cannot reach the VPS itself.
func publicOnly(_, address string, _ syscall.RawConn) error {
	host, _, err := net.SplitHostPort(address)
	if err != nil {
		return err
	}
	if !IsPublic(net.ParseIP(host)) {
		return errors.New("destination is not a public address")
	}
	return nil
}

var sharedAddressSpace = &net.IPNet{IP: net.IPv4(100, 64, 0, 0), Mask: net.CIDRMask(10, 32)}

func IsPublic(ip net.IP) bool {
	return ip != nil && ip.IsGlobalUnicast() && !ip.IsPrivate() && !ip.IsLoopback() &&
		!ip.IsLinkLocalUnicast() && !sharedAddressSpace.Contains(ip)
}

func (s *Server) admit(source string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.clients >= s.MaxClients || s.sources[source] >= s.PerSource {
		return false
	}
	s.clients++
	s.sources[source]++
	return true
}

func (s *Server) release(source string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.clients--
	if s.sources[source]--; s.sources[source] <= 0 {
		delete(s.sources, source)
	}
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if r.URL.Path == "/health" {
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"ok":true,"protocol":"wisp/1"}`))
		return
	}
	if r.URL.Path != "/" {
		http.NotFound(w, r)
		return
	}
	source, _, _ := net.SplitHostPort(r.RemoteAddr)
	// Only the loopback Caddy connection may supply its overwritten source header.
	if ip := net.ParseIP(source); ip != nil && ip.IsLoopback() {
		if forwarded := r.Header.Get("X-Relay-Client-IP"); net.ParseIP(forwarded) != nil {
			source = forwarded
		}
	}
	if !s.admit(source) {
		http.Error(w, "too many connections", http.StatusTooManyRequests)
		return
	}
	defer s.release(source)
	// Default origin checks reject other websites' pages; the launcher sends no Origin.
	conn, err := websocket.Accept(w, r, &websocket.AcceptOptions{CompressionMode: websocket.CompressionDisabled})
	if err != nil {
		return
	}
	defer conn.CloseNow()
	conn.SetReadLimit(256 << 10)
	ctx, cancel := context.WithTimeout(context.Background(), s.MaxSession)
	defer cancel()
	(&session{server: s, conn: conn, ctx: ctx, cancel: cancel, streams: map[uint32]*stream{}}).run()
}

type session struct {
	server   *Server
	conn     *websocket.Conn
	ctx      context.Context
	cancel   context.CancelFunc
	active   atomic.Int64 // unix nanoseconds of the last byte in either direction
	mu       sync.Mutex
	streams  map[uint32]*stream
	finished sync.WaitGroup
}

type stream struct {
	id     uint32
	queue  chan []byte
	once   sync.Once
	closed chan struct{}
}

func packet(kind byte, id uint32, payload []byte) []byte {
	frame := make([]byte, 5+len(payload))
	frame[0] = kind
	binary.LittleEndian.PutUint32(frame[1:5], id)
	copy(frame[5:], payload)
	return frame
}

func continuePayload(buffer uint32) []byte {
	return binary.LittleEndian.AppendUint32(nil, buffer)
}

func (s *session) send(kind byte, id uint32, payload []byte) error {
	ctx, cancel := context.WithTimeout(s.ctx, 30*time.Second)
	defer cancel()
	return s.conn.Write(ctx, websocket.MessageBinary, packet(kind, id, payload))
}

func (s *session) touch() { s.active.Store(time.Now().UnixNano()) }

func (s *session) run() {
	defer s.finished.Wait()
	defer s.closeAll()
	defer s.cancel()
	s.touch()
	go s.watchIdle()
	if s.send(packetContinue, 0, continuePayload(s.server.Buffer)) != nil {
		return
	}
	for {
		kind, data, err := s.conn.Read(s.ctx)
		if err != nil {
			return
		}
		if kind != websocket.MessageBinary || len(data) < 5 {
			s.conn.Close(websocket.StatusPolicyViolation, "invalid wisp packet")
			return
		}
		s.touch()
		id := binary.LittleEndian.Uint32(data[1:5])
		payload := data[5:]
		switch data[0] {
		case packetConnect:
			s.connect(id, payload)
		case packetData:
			s.data(id, payload)
		case packetClose:
			if id == 0 {
				return
			}
			s.remove(id)
		case packetContinue:
			// The server never waits for credit; WISP v1 has no flow control downstream.
		default:
			s.conn.Close(websocket.StatusPolicyViolation, "unknown wisp packet")
			return
		}
	}
}

func (s *session) watchIdle() {
	ticker := time.NewTicker(5 * time.Second)
	defer ticker.Stop()
	for {
		select {
		case <-s.ctx.Done():
			return
		case <-ticker.C:
			if time.Since(time.Unix(0, s.active.Load())) > s.server.IdleTimeout {
				s.conn.Close(websocket.StatusGoingAway, "idle")
				s.cancel()
				return
			}
		}
	}
}

func (s *session) refuse(id uint32, reason byte) {
	_ = s.send(packetClose, id, []byte{reason})
}

func (s *session) connect(id uint32, payload []byte) {
	if id == 0 || len(payload) < 4 {
		s.refuse(id, closeInvalid)
		return
	}
	port := binary.LittleEndian.Uint16(payload[1:3])
	host := string(payload[3:])
	if payload[0] != streamTCP || port != s.server.Port || !s.server.Hosts[host] {
		s.refuse(id, closeBlocked)
		return
	}
	// Twice the advertised credit: packets already in flight when a CONTINUE
	// is sent are counted by the client and by this queue.
	st := &stream{id: id, queue: make(chan []byte, 2*s.server.Buffer), closed: make(chan struct{})}
	s.mu.Lock()
	if _, exists := s.streams[id]; exists || len(s.streams) >= s.server.MaxStreams {
		s.mu.Unlock()
		s.refuse(id, closeThrottled)
		return
	}
	s.streams[id] = st
	s.mu.Unlock()
	s.finished.Add(1)
	go func() {
		defer s.finished.Done()
		s.pump(st, net.JoinHostPort(host, strconv.Itoa(int(port))))
	}()
}

// pump dials the destination, copies its bytes to the client and drains the
// client's DATA queue into it, granting new credit as the queue empties.
func (s *session) pump(st *stream, address string) {
	dialCtx, cancel := context.WithTimeout(s.ctx, 15*time.Second)
	upstream, err := s.server.Dial(dialCtx, address)
	cancel()
	if err != nil {
		if s.drop(st) {
			s.refuse(st.id, closeUnreachable)
		}
		return
	}
	go func() {
		<-st.closed
		upstream.Close()
	}()

	go func() {
		buffer := s.server.Buffer
		written := uint32(0)
		for {
			select {
			case <-st.closed:
				return
			case chunk := <-st.queue:
				if _, err := upstream.Write(chunk); err != nil {
					if s.drop(st) {
						s.refuse(st.id, closeNetworkError)
					}
					return
				}
				s.touch()
				if written++; written >= buffer/2 {
					written = 0
					free := buffer - min(buffer, uint32(len(st.queue)))
					if s.send(packetContinue, st.id, continuePayload(free)) != nil {
						s.drop(st)
						return
					}
				}
			}
		}
	}()

	chunk := make([]byte, 32<<10)
	for {
		n, err := upstream.Read(chunk)
		if n > 0 {
			s.touch()
			if s.send(packetData, st.id, chunk[:n]) != nil {
				s.drop(st)
				return
			}
		}
		if err != nil {
			reason := byte(closeVoluntary)
			if !errors.Is(err, io.EOF) {
				reason = closeNetworkError
			}
			if s.drop(st) {
				s.refuse(st.id, reason)
			}
			return
		}
	}
}

func (s *session) data(id uint32, payload []byte) {
	s.mu.Lock()
	st := s.streams[id]
	s.mu.Unlock()
	if st == nil {
		return // Late data for a stream that has already closed.
	}
	select {
	case st.queue <- append([]byte(nil), payload...):
	default:
		// The client ignored flow control.
		if s.drop(st) {
			s.refuse(id, closeThrottled)
		}
	}
}

// drop forgets a stream and closes its upstream connection. It reports
// whether this call removed it, so only one CLOSE is sent per stream.
func (s *session) drop(st *stream) bool {
	s.mu.Lock()
	current := s.streams[st.id] == st
	if current {
		delete(s.streams, st.id)
	}
	s.mu.Unlock()
	st.once.Do(func() { close(st.closed) })
	return current
}

func (s *session) remove(id uint32) {
	s.mu.Lock()
	st := s.streams[id]
	s.mu.Unlock()
	if st != nil {
		s.drop(st)
	}
}

func (s *session) closeAll() {
	s.mu.Lock()
	streams := make([]*stream, 0, len(s.streams))
	for _, st := range s.streams {
		streams = append(streams, st)
	}
	s.mu.Unlock()
	for _, st := range streams {
		s.drop(st)
	}
}
