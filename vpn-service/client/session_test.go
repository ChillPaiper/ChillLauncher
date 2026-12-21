package client

import (
	"context"
	"encoding/base64"
	"encoding/binary"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/protocol"
)

func TestDirectEndpointIsWSSOnly(t *testing.T) {
	const alternate = "wss://example.test:9443/vpn/v1/rooms"
	if got, err := coordinatorURL(true, alternate); err != nil || got != alternate {
		t.Fatal(got, err)
	}
	for _, bad := range []string{"", "ws://test", "wss:///path", "wss://user@host", "wss://host?a", "wss://host?", "wss://host#frag", "wss://host#", "wss://host:", "wss://host:0", "wss://host:65536"} {
		if _, err := coordinatorURL(true, bad); err == nil {
			t.Errorf("accepted %q", bad)
		}
		if got, err := coordinatorURL(false, bad); err != nil || got != Endpoint {
			t.Errorf("ordinary room changed endpoint: %s %v", got, err)
		}
	}
}

// Full WS invite, authenticated UDP registration, traversal, encrypted game packet,
// coordinator outage and resume. All sockets are loopback, both TUNs are in memory.
func TestDirectRoomEndToEnd(t *testing.T) {
	testDirectRoom(t, false, false)
}

func TestTicketRoomEndToEnd(t *testing.T) {
	testDirectRoom(t, true, false)
}

func TestPersistentRoomEndToEnd(t *testing.T) {
	testDirectRoom(t, false, true)
}

func testDirectRoom(t *testing.T, tickets, persistent bool) {
	registration := ""
	if persistent {
		registration = strings.Repeat("00", 32)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	udp, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	b := broker.New(udp.LocalAddr().(*net.UDPAddr).Port)
	b.UDPHost = "127.0.0.1"
	go b.ServeUDP(ctx, udp)
	var disconnected atomic.Bool
	var sockets sync.Map
	ws := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if disconnected.Load() {
			http.Error(w, "coordinator offline", 503)
			return
		}
		b.ServeHTTP(w, r)
	}))
	ws.Config.ConnState = func(c net.Conn, state http.ConnState) {
		if state == http.StateHijacked {
			sockets.Store(c, true)
		}
	}
	ws.Start()
	defer ws.Close()
	endpoint := "ws" + strings.TrimPrefix(ws.URL, "http") + "/vpn/v1/rooms"
	if !loopbackCoordinator(endpoint) {
		t.Fatal("not loopback")
	}
	host, guest := fake(), fake()
	hostState, guestState := make(chan Status, 100), make(chan Status, 100)
	invites, issued := make(chan broker.Invitation, 1), make(chan broker.Invitation, 1)
	finished := make(chan error, 2)
	const profile = "fixture"
	go func() {
		finished <- run(ctx, endpoint, Config{Mode: "host", Registration: registration, Tickets: tickets, DirectOnly: true, Port: 25565, SignedProfile: profile, Invites: invites, OnInvite: func(v broker.Invitation) { issued <- v }, Factory: func(byte, uint16) (Device, error) { return host, nil }, OnStatus: func(s Status) { hostState <- s }})
	}()
	wait := func(ch <-chan Status, state string, direct bool) Status {
		t.Helper()
		for {
			select {
			case s := <-ch:
				if persistent && !broker.CodePattern.MatchString(s.Code) {
					t.Fatal("invitation exposed in status")
				}
				if tickets {
					if s.Code != ticketStatusCode || !broker.CodePattern.MatchString(s.Code) {
						t.Fatal("room code leaked")
					}
					for _, m := range s.Members {
						if m.Profile != nil {
							t.Fatal("ticket proof leaked")
						}
					}
				}
				if s.Mode == "guest" && s.Transport != "direct" && (s.LocalAddress != "" || s.SignedProfile != "" || s.State == "connected") {
					t.Fatalf("premature readiness: %+v", s)
				}
				if s.Transport == "relay" || !s.DirectOnly {
					t.Fatalf("downgrade: %+v", s)
				}
				if s.State == state && (!direct || s.DirectPeers == 1 && s.Transport == "direct") {
					return s
				}
			case err := <-finished:
				t.Fatalf("client exited early: %v", err)
			case <-ctx.Done():
				t.Fatalf("timeout waiting for %s", state)
			}
		}
	}
	wait(hostState, "connected", false)
	invites <- broker.Invitation{ID: "11111111-2222-4333-8444-555555555555"}
	var invite broker.Invitation
	select {
	case invite = <-issued:
		if invite.Code == "" {
			t.Fatal("no invite")
		}
	case <-ctx.Done():
		t.Fatal("invite timed out")
	}
	code, ticket := invite.Code, ""
	if persistent && (code != "66687AADF862BD776C8F" || invite.TTL != 0) {
		t.Fatal("wrong persistent invite")
	}
	if tickets {
		ticket, code = code, ""
		if !strings.HasPrefix(ticket, ticketPrefix) || invite.TTL != 600 || len(ticket) > 4096 {
			t.Fatal("invalid ticket")
		}
	}
	go func() {
		finished <- run(ctx, endpoint, Config{Mode: "guest", DirectOnly: true, Code: code, Ticket: ticket, Factory: func(byte, uint16) (Device, error) { return guest, nil }, OnStatus: func(s Status) { guestState <- s }})
	}()
	wait(hostState, "connected", true)
	ready := wait(guestState, "connected", true)
	if ready.LocalAddress != "10.100.10.1:25565" || ready.SignedProfile != profile {
		t.Fatalf("wrong guest profile: %+v", ready)
	}
	if tickets {
		// Even a participant who extracts the six-character code and joins
		// the legacy broker cannot become an authorized TAP/TUN peer.
		token, err := parseTicket(ticket, time.Now())
		if err != nil {
			t.Fatal(err)
		}
		c, assignment, err := handshake(ctx, endpoint, broker.Join{Type: "join", Public: ticketKey(t), Code: token.Code}, &roomRoute{})
		if err != nil {
			t.Fatal(err)
		}
		defer c.CloseNow()
		if len(assignment.Members) != 3 || assignment.SignedProfile != "" {
			t.Fatal("normal v1 control room expected")
		}
		for _, member := range assignment.Members {
			if member.Profile != nil && !strings.HasPrefix(member.Profile.Nickname, ticketPrefix) {
				t.Fatal("unexpected ticket profile")
			}
		}
		for range 2 {
			got := wait(hostState, "connected", true)
			if got.Participants != 2 || len(got.Members) != 2 {
				t.Fatal("unauthorized peer admitted")
			}
		}
	}
	transmit := func() {
		t.Helper()
		frame := packet(2, 1)
		copy(frame[12:20], []byte{10, 100, 10, 2, 10, 100, 10, 1})
		frame[32], frame[33] = 0x50, 0x02
		guest.out <- frame
		select {
		case got := <-host.in:
			if string(got) != string(frame) {
				t.Fatal("packet changed")
			}
		case <-time.After(2 * time.Second):
			t.Fatal("UDP packet lost")
		}
	}
	transmit()
	disconnected.Store(true)
	sockets.Range(func(k, v any) bool { _ = k.(net.Conn).Close(); return true })
	wait(hostState, "reconnecting", true)
	wait(guestState, "reconnecting", true)
	transmit()
	disconnected.Store(false)
	wait(hostState, "connected", true)
	wait(guestState, "connected", true)
	transmit()
	cancel()
	for range 2 {
		select {
		case <-finished:
		case <-time.After(3 * time.Second):
			t.Fatal("client failed to stop")
		}
	}
}

func TestDirectLeaveAndOutage(t *testing.T) {
	a, _ := protocol.NewKey()
	b, _ := protocol.NewKey()
	public := base64.StdEncoding.EncodeToString(a.PublicKey().Bytes())
	peer := base64.StdEncoding.EncodeToString(b.PublicKey().Bytes())
	alive := &link{public: peer, endpoint: &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1), Port: 1234}, direct: time.Now()}
	e := &engine{cfg: Config{DirectOnly: true, Mode: "host"}, welcome: broker.Welcome{Slot: 1, Port: 25565}, privatePublic: public, links: map[byte]*link{2: alive}}
	self := []broker.Member{{Slot: 1, Connected: true, Public: public}}
	if err := e.members(self); err != nil || e.links[2] != alive || !alive.offline {
		t.Fatal("lost direct peer with coordinator lease", err)
	}
	if err := e.updateMembers(self, 2); err != nil || e.links[2] != nil {
		t.Fatal("explicit leave did not revoke", err)
	}
	e.links[2] = alive
	alive.direct = time.Time{}
	if e.send(context.Background(), 2, protocol.Probe, nil) == nil {
		t.Fatal("stale peer reconnected without coordinator")
	}
	reply := packet(1, 2)
	binary.BigEndian.PutUint16(reply[20:22], 25565)
	binary.BigEndian.PutUint16(reply[22:24], 40000)
	reply[33] = 0x02
	if e.validate(reply, 1, 2) == nil {
		t.Fatal("host created a new guest TCP connection")
	}
	reply[33] = 0x12
	if err := e.validate(reply, 1, 2); err != nil {
		t.Fatal(err)
	}
}

func TestServerLeaseRestoredAfterCoordinatorRestart(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 12*time.Second)
	defer cancel()
	var active atomic.Pointer[broker.Server]
	restart := func() {
		b := broker.New(44444)
		b.UDPHost = "127.0.0.1"
		active.Store(b)
	}
	restart()
	var sockets sync.Map
	ws := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { active.Load().ServeHTTP(w, r) }))
	ws.Config.ConnState = func(c net.Conn, state http.ConnState) {
		if state == http.StateHijacked {
			sockets.Store(c, true)
		}
	}
	ws.Start()
	defer ws.Close()
	url := "ws" + strings.TrimPrefix(ws.URL, "http") + "/vpn/v1/rooms"
	issued := make(chan broker.Invitation, 1)
	requests := make(chan broker.Invitation, 1)
	changes := make(chan Status, 20)
	done := make(chan error, 1)
	go func() {
		done <- run(ctx, url, Config{
			Mode: "host", Registration: strings.Repeat("00", 32), DirectOnly: true, Port: 25565, SignedProfile: "fixture",
			Factory:  func(byte, uint16) (Device, error) { return fake(), nil },
			OnStatus: func(s Status) { changes <- s }, Invites: requests, OnInvite: func(v broker.Invitation) { issued <- v },
		})
	}()
	wait := func(state string) {
		t.Helper()
		for {
			select {
			case s := <-changes:
				if s.State == state {
					return
				}
			case err := <-done:
				t.Fatal("unexpected exit", err)
			case <-ctx.Done():
				t.Fatal("timed out waiting for state", state)
			}
		}
	}
	wait("connected")
	restart()
	sockets.Range(func(k, v any) bool { _ = k.(net.Conn).Close(); return true })
	wait("reconnecting")
	wait("connected")
	requests <- broker.Invitation{ID: "11111111-2222-4333-8444-555555555555"}
	select {
	case reply := <-issued:
		if reply.Code != "66687AADF862BD776C8F" {
			t.Fatal("permanent code changed")
		}
	case <-ctx.Done():
		t.Fatal("invite timed out after restart")
	}
	cancel()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("server client did not stop")
	}
}
