package client

import (
	"context"
	"encoding/base64"
	"net"
	"net/netip"
	"testing"
	"time"

	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/protocol"
)

func TestHomeNetworkScope(t *testing.T) {
	for _, tc := range []struct{ cidr, want string }{
		{"192.168.42.110/24", "192.168.42.255"}, {"172.18.6.1/20", "172.18.15.255"}, {"10.0.7.2/30", "10.0.7.3"},
		{"192.168.42.0/24", ""}, {"10.10.0.2/24", ""}, {"10.100.10.1/24", ""}, {"10.10.0.1/28", ""}, {"127.0.0.1/8", ""},
		{"203.0.113.1/24", ""}, {"192.168.42.110/31", ""}, {"10.0.0.2/32", ""}, {"fd00::1/64", ""},
	} {
		addr := netip.MustParsePrefix(tc.cidr)
		lan, ok := localNetwork(addr.Addr(), addr.Bits())
		if ok != (tc.want != "") || ok && lan.broadcast.String() != tc.want {
			t.Errorf("%s -> %v, %v", tc.cidr, lan, ok)
		}
	}
}

// Use real loopback sockets and an injected directly attached network.
// No public coordinator, LAN broadcast or privileged adapter is needed.
func TestLocalGuestWithUnreachablePublicRoute(t *testing.T) {
	a, _ := protocol.NewKey()
	b, _ := protocol.NewKey()
	public := base64.StdEncoding.EncodeToString(a.PublicKey().Bytes())
	remote := base64.StdEncoding.EncodeToString(b.PublicKey().Bytes())
	id := "1234567890123456"
	ha, _ := protocol.NewCipher(a, b.PublicKey().Bytes(), id, 1, 2)
	gb, _ := protocol.NewCipher(b, a.PublicKey().Bytes(), id, 2, 1)
	socket := func() *net.UDPConn {
		conn, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { conn.Close() })
		return conn
	}
	guest := socket()
	addr := guest.LocalAddr().(*net.UDPAddr)
	alt := socket().LocalAddr().(*net.UDPAddr)
	peer := &link{cipher: ha, public: remote}
	e := &engine{cfg: Config{DirectOnly: true, Mode: "host"}, privatePublic: public,
		welcome: broker.Welcome{Slot: 1, Port: 25565}, links: map[byte]*link{2: peer}, udp: socket(), device: fake(),
		lans: []lanNetwork{{netip.MustParsePrefix("127.0.0.0/8"), netip.MustParseAddr("127.255.255.255")}}}
	send := func(kind byte, from *net.UDPAddr) error {
		var data []byte
		if kind == protocol.Data {
			data = packet(2, 1)
		}
		frame, err := gb.Seal(kind, data)
		if err != nil {
			t.Fatal(err)
		}
		return e.receive(frame, from)
	}
	if send(protocol.Ack, addr) == nil || send(protocol.Data, addr) == nil || send(protocol.Probe, &net.UDPAddr{IP: net.IPv4(192, 168, 42, 2), Port: 1234}) == nil {
		t.Fatal("unsolicited handshake or data accepted")
	}
	bad, _ := gb.Seal(protocol.Probe, nil)
	bad[len(bad)-1] ^= 1
	if e.receive(bad, addr) == nil || peer.candidate != nil {
		t.Fatal("unverified local candidate")
	}
	if err := send(protocol.Probe, addr); err != nil {
		t.Fatal(err)
	}
	if directNow(peer) || send(protocol.Ack, alt) == nil || send(protocol.Data, addr) == nil {
		t.Fatal("did not wait for matching ACK")
	}
	guest.SetReadDeadline(time.Now().Add(2 * time.Second))
	for _, want := range []byte{protocol.Probe, protocol.Ack} {
		buf := make([]byte, protocol.MaxFrame)
		n, _, err := guest.ReadFromUDP(buf)
		if err != nil {
			t.Fatal(err)
		}
		kind, body, err := gb.Open(buf[:n])
		if err != nil || kind != want || len(body) != 0 {
			t.Fatal("unexpected challenge", err)
		}
	}
	if err := send(protocol.Ack, addr); err != nil || !directNow(peer) || !peer.local {
		t.Fatal("no local connection", err)
	}
	members := []broker.Member{{Slot: 1, Public: public, Connected: true}, {Slot: 2, Public: remote, Connected: true, Endpoint: "203.0.113.21:29389"}}
	if err := e.members(members); err != nil {
		t.Fatal(err)
	}
	if send(protocol.Ack, peer.wan) != nil || !sameAddress(peer.endpoint, addr) || send(protocol.Data, peer.wan) == nil || send(protocol.Data, alt) == nil {
		t.Fatal("broker update or unrelated source displaced the active LAN path")
	}
	if err := send(protocol.Data, addr); err != nil {
		t.Fatal(err)
	}
	e.reconnecting = true
	if send(protocol.Probe, alt) == nil || send(protocol.Data, addr) != nil {
		t.Fatal("incorrect outage policy")
	}
	peer.direct = time.Time{}
	if send(protocol.Probe, addr) == nil {
		t.Fatal("stale session resumed without coordinator")
	}
	e.reconnecting = false
	if err := send(protocol.Ack, peer.wan); err != nil || peer.local || !sameAddress(peer.endpoint, peer.wan) {
		t.Fatal("public fallback failed", err)
	}
}

func TestGuestDiscoversOnlyHost(t *testing.T) {
	lan, ok := localNetwork(netip.MustParseAddr("192.168.42.110"), 24)
	if !ok {
		t.Fatal("missing LAN")
	}
	e := &engine{welcome: broker.Welcome{Slot: 2}, lans: []lanNetwork{lan}, links: map[byte]*link{1: {offline: true}}}
	addr := &net.UDPAddr{IP: net.IPv4(192, 168, 42, 30), Port: lanProbePort}
	if !e.localPeer(1, addr) || e.localPeer(3, addr) {
		t.Fatal("wrong discovery scope")
	}
	addr.Port++
	if e.localPeer(1, addr) {
		t.Fatal("wrong discovery port")
	}
	e.probePeer(context.Background(), 1) // offline peer, no socket or session
}
