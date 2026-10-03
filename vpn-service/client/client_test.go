package client

import (
	"chilllauncher/vpn/broker"
	"context"
	"encoding/binary"
	"io"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"
)

type fakeAdapter struct {
	out, in chan []byte
	done    chan struct{}
	once    sync.Once
}

func fake() *fakeAdapter {
	return &fakeAdapter{out: make(chan []byte, 4), in: make(chan []byte, 4), done: make(chan struct{})}
}
func (f *fakeAdapter) Read(buffer []byte) (int, error) {
	select {
	case bytes := <-f.out:
		return copy(buffer, bytes), nil
	case <-f.done:
		return 0, io.EOF
	}
}
func (f *fakeAdapter) Write(bytes []byte) error {
	select {
	case f.in <- append([]byte(nil), bytes...):
		return nil
	case <-f.done:
		return io.EOF
	}
}
func (f *fakeAdapter) Close() error { f.once.Do(func() { close(f.done) }); return nil }
func packet(src, dst byte) []byte {
	bytes := make([]byte, 40)
	bytes[0] = 0x45
	bytes[9] = 6
	binary.BigEndian.PutUint16(bytes[2:4], 40)
	copy(bytes[12:20], []byte{10, 10, 0, src, 10, 10, 0, dst})
	binary.BigEndian.PutUint16(bytes[20:22], 40000)
	binary.BigEndian.PutUint16(bytes[22:24], 25565)
	return bytes
}
func TestTwoClientsCarryMinecraftPacketsWithUDPDisabled(t *testing.T) {
	server := httptest.NewServer(broker.New(3480))
	defer server.Close()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	url := "ws" + strings.TrimPrefix(server.URL, "http") + "/vpn/v1/rooms"
	host := fake()
	guest := fake()
	status := make(chan Status, 8)
	done := make(chan error, 2)
	go func() {
		done <- run(ctx, url, Config{Mode: "host", Port: 25565, DisableUDP: true, Factory: func(slot byte, port uint16) (Device, error) {
			if slot != 1 || port != 25565 {
				t.Error("host assignment")
			}
			return host, nil
		}, OnStatus: func(s Status) {
			select {
			case status <- s:
			default:
			}
		}})
	}()
	var created Status
	select {
	case created = <-status:
	case <-time.After(3 * time.Second):
		t.Fatal("host did not connect")
	}
	go func() {
		done <- run(ctx, url, Config{Mode: "guest", Code: created.Code, DisableUDP: true, Factory: func(slot byte, port uint16) (Device, error) {
			if slot != 2 || port != 25565 {
				t.Error("guest assignment")
			}
			return guest, nil
		}, OnStatus: func(s Status) {}})
	}()
	deadline := time.After(3 * time.Second)
	for {
		select {
		case s := <-status:
			if s.Participants == 2 {
				goto ready
			}
		case <-deadline:
			t.Fatal("members not ready")
		}
	}
ready:
	guest.out <- packet(2, 1)
	select {
	case received := <-host.in:
		if string(received) != string(packet(2, 1)) {
			t.Fatal("packet changed")
		}
	case <-time.After(3 * time.Second):
		t.Fatal("relay did not deliver with UDP disabled")
	}
	// The same tunnel rejects an attempt to reach a Windows file-sharing port.
	blocked := packet(2, 1)
	binary.BigEndian.PutUint16(blocked[22:24], 445)
	guest.out <- blocked
	select {
	case <-host.in:
		t.Fatal("unrelated Windows service exposed")
	case <-time.After(50 * time.Millisecond):
	}
	cancel()
	for i := 0; i < 2; i++ {
		select {
		case <-done:
		case <-time.After(3 * time.Second):
			t.Fatal("client did not stop")
		}
	}
}
