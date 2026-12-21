package client

import (
	"context"
	"encoding/base64"
	"net"
	"net/netip"
	"strings"
	"testing"
	"time"

	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/protocol"
)

// Model a NAT that assigns the guest one source port for registration and
// another for traffic to the host. A private endpoint is never a WAN candidate.
func TestRoomPortChange(t *testing.T) {
	for _, mode := range []string{"ordinary", "server"} {
		t.Run(mode, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
			defer cancel()
			makePeer := func(slot byte) *engine {
				sock, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
				if err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() { sock.Close() })
				return &engine{loopback: true, cfg: Config{DirectOnly: mode == "server"}, udp: sock, device: fake(), welcome: broker.Welcome{Slot: slot, Port: 25565}, links: map[byte]*link{}}
			}
			host, guest := makePeer(1), makePeer(2)
			mapping := makePeer(2)
			a, _ := protocol.NewKey()
			b, _ := protocol.NewKey()
			id := "1234567890123456"
			ha, _ := protocol.NewCipher(a, b.PublicKey().Bytes(), id, 1, 2)
			gb, _ := protocol.NewCipher(b, a.PublicKey().Bytes(), id, 2, 1)
			host.privatePublic = base64.StdEncoding.EncodeToString(a.PublicKey().Bytes())
			guest.privatePublic = base64.StdEncoding.EncodeToString(b.PublicKey().Bytes())
			host.links[2] = &link{cipher: ha, public: guest.privatePublic}
			guest.links[1] = &link{cipher: gb, public: host.privatePublic}
			members := []broker.Member{{Slot: 1, Connected: true, Public: host.privatePublic, Endpoint: host.udp.LocalAddr().String()},
				{Slot: 2, Connected: true, Public: guest.privatePublic, Endpoint: mapping.udp.LocalAddr().String()}}
			if err := host.members(members); err != nil {
				t.Fatal(err)
			}
			if err := guest.members(members); err != nil {
				t.Fatal(err)
			}
			from := guest.udp.LocalAddr().(*net.UDPAddr)
			if !host.allowedSource(host.links[2], 2, protocol.Probe, from) || host.allowedSource(host.links[2], 2, protocol.Ack, from) || host.allowedSource(host.links[2], 2, protocol.Data, from) {
				t.Fatal("only a probe can introduce the peer port")
			}
			go host.readUDP(ctx)
			go guest.readUDP(ctx)
			guest.probePeer(ctx, 1)
			for _, e := range []*engine{host, guest} {
				for {
					e.mu.Lock()
					ok := directNow(e.links[3-e.welcome.Slot])
					e.mu.Unlock()
					if ok {
						break
					}
					select {
					case <-ctx.Done():
						t.Fatal("no ACK after port change")
					case <-time.After(time.Millisecond):
					}
				}
			}
			if err := host.members(members); err != nil {
				t.Fatal(err)
			}
			host.mu.Lock()
			preserved := sameAddress(host.links[2].endpoint, from) && !host.links[2].local
			host.mu.Unlock()
			if !preserved {
				t.Fatal("membership reverted the working internet route")
			}
			if err := guest.send(ctx, 1, protocol.Data, packet(2, 1)); err != nil {
				t.Fatal(err)
			}
			select {
			case <-host.device.(*fakeAdapter).in:
			case <-ctx.Done():
				t.Fatal("game data lost")
			}
		})
	}
}

func TestRouteDiagnostics(t *testing.T) {
	e := &engine{routeStarted: time.Now().Add(-8 * time.Second), links: map[byte]*link{1: {}}}
	if e.routeStatus() != "missing" {
		t.Fatal("missing registration")
	}
	e.ownEndpoint = netip.MustParseAddrPort("10.8.0.2:29361")
	if e.routeStatus() != "private" {
		t.Fatal("tunnel misidentified")
	}
	e.links[1].wan = net.UDPAddrFromAddrPort(e.ownEndpoint)
	if msg := e.pathTimeoutError().Error(); !strings.Contains(msg, "хоста") || strings.Contains(msg, "10.8.") {
		t.Fatal(msg)
	}
	e.ownEndpoint = netip.MustParseAddrPort("198.51.100.10:30445")
	if e.routeStatus() != "public" {
		t.Fatal("public registration")
	}
	e.directRoute = true
	if e.routeStatus() != "direct" {
		t.Fatal("selected interface")
	}
	p := &link{wan: net.UDPAddrFromAddrPort(e.ownEndpoint)}
	for _, ip := range []string{"10.8.0.2", "100.65.0.1", "127.0.0.1", "::1", "192.168.3.1", "169.254.1.1", "224.2.2.2"} {
		if usableInternet(netip.MustParseAddr(ip)) {
			t.Fatalf("invalid public endpoint %s", ip)
		}
	}
	alt := &net.UDPAddr{IP: net.ParseIP("198.51.100.10"), Port: 30901}
	if !e.allowedSource(p, 1, protocol.Probe, alt) {
		t.Fatal("new port blocked")
	}
	alt.IP = net.ParseIP("198.51.100.11")
	if e.allowedSource(p, 1, protocol.Probe, alt) {
		t.Fatal("unrelated address accepted")
	}
}
