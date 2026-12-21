package client

import (
	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/protocol"
	"context"
	"encoding/binary"
	"net"
	"testing"
	"time"
)

func TestNoFallbackWithoutUDP(t *testing.T) {
	key, _ := protocol.NewKey()
	peer, _ := protocol.NewKey()
	c, _ := protocol.NewCipher(key, peer.PublicKey().Bytes(), "1234567890123456", 2, 1)
	e := &engine{cfg: Config{DirectOnly: true, Mode: "guest"}, links: map[byte]*link{1: {cipher: c}}, welcome: broker.Welcome{Port: 25565, Slot: 2}}
	e.cfg.OnStatus = func(s Status) {
		if s.State == "connected" || s.Transport == "relay" || s.LocalAddress != "" {
			t.Fatal("premature ready state")
		}
	}
	e.status()
	if e.send(context.Background(), 1, protocol.Data, packet(2, 1)) == nil {
		t.Fatal("game entered relay queue")
	}
	if e.receive(nil, nil) == nil {
		t.Fatal("relay accepted")
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	e.watchPathFor(ctx, cancel, 10*time.Millisecond, time.Millisecond)
	if e.pathError() == nil || ctx.Err() == nil {
		t.Fatal("no path error")
	}
	now := time.Now()
	if !e.resumeDeadline(now).IsZero() {
		t.Fatal("active direct session has implicit timeout")
	}
	e.cfg.CoordinatorTimeout = 25 * time.Second
	if e.resumeDeadline(now).Sub(now) != 25*time.Second {
		t.Fatal("wrong timeout")
	}
}
func TestEncryptedUDPContinuesWithoutCoordinator(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	makeEngine := func(slot byte) *engine {
		sock, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { sock.Close() })
		return &engine{cfg: Config{DirectOnly: true}, welcome: broker.Welcome{Slot: slot, Port: 25565}, udp: sock, device: fake(), links: map[byte]*link{}}
	}
	host, guest := makeEngine(1), makeEngine(2)
	a, _ := protocol.NewKey()
	b, _ := protocol.NewKey()
	id := "1234567890123456"
	ha, _ := protocol.NewCipher(a, b.PublicKey().Bytes(), id, 1, 2)
	gb, _ := protocol.NewCipher(b, a.PublicKey().Bytes(), id, 2, 1)
	host.links[2] = &link{cipher: ha, endpoint: guest.udp.LocalAddr().(*net.UDPAddr)}
	guest.links[1] = &link{cipher: gb, endpoint: host.udp.LocalAddr().(*net.UDPAddr)}
	if guest.send(ctx, 1, protocol.Data, packet(2, 1)) == nil {
		t.Fatal("data before probe")
	}
	go host.readUDP(ctx)
	go guest.readUDP(ctx)
	if err := host.send(ctx, 2, protocol.Probe, nil); err != nil {
		t.Fatal(err)
	}
	if err := guest.send(ctx, 1, protocol.Probe, nil); err != nil {
		t.Fatal(err)
	}
	for _, e := range []*engine{host, guest} {
		end := time.Now().Add(2 * time.Second)
		for {
			e.mu.Lock()
			ready := directNow(e.links[3-e.welcome.Slot])
			e.mu.Unlock()
			if ready {
				break
			}
			if time.Now().After(end) {
				t.Fatal("no UDP ACK")
			}
			time.Sleep(time.Millisecond)
		}
	}
	for _, lost := range []bool{false, true} {
		guest.mu.Lock()
		guest.reconnecting = lost
		guest.mu.Unlock()
		frame := make([]byte, protocol.MTU)
		copy(frame, packet(2, 1))
		binary.BigEndian.PutUint16(frame[2:4], uint16(len(frame)))
		if err := guest.send(ctx, 1, protocol.Data, frame); err != nil {
			t.Fatal(err)
		}
		select {
		case data := <-host.device.(*fakeAdapter).in:
			if !translateServerTCP(data, true) || string(data) != string(frame) {
				t.Fatal("data changed")
			}
		case <-time.After(2 * time.Second):
			t.Fatal("packet missing")
		}
	}
	if OuterIPv4Size != 1338 {
		t.Fatal("bad relay or MTU")
	}
	bad := packet(2, 1)
	bad[9] = 1
	bad[20] = 8
	if host.validate(bad, 2, 1) == nil {
		t.Fatal("ICMP allowed")
	}
	bad = packet(2, 1)
	binary.BigEndian.PutUint16(bad[22:24], 22)
	if host.validate(bad, 2, 1) == nil {
		t.Fatal("SSH allowed")
	}
	guest.udp.Close()
	if guest.send(ctx, 1, protocol.Data, packet(2, 1)) == nil {
		t.Fatal("failed UDP used relay")
	}
}
