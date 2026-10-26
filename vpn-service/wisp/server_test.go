package wisp

import (
	"bytes"
	"context"
	"encoding/binary"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

// upstream accepts one connection, echoes what it reads with a prefix and
// closes after the first chunk.
func upstream(t *testing.T) net.Listener {
	t.Helper()
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { listener.Close() })
	go func() {
		for {
			conn, err := listener.Accept()
			if err != nil {
				return
			}
			go func() {
				defer conn.Close()
				buffer := make([]byte, 1024)
				n, err := conn.Read(buffer)
				if err != nil {
					return
				}
				conn.Write(append([]byte("echo:"), buffer[:n]...))
			}()
		}
	}()
	return listener
}

func relay(t *testing.T, target net.Listener, configure func(*Server)) (*Server, string) {
	t.Helper()
	server := New()
	server.Dial = func(ctx context.Context, _ string) (net.Conn, error) {
		return (&net.Dialer{}).DialContext(ctx, "tcp", target.Addr().String())
	}
	if configure != nil {
		configure(server)
	}
	httpServer := httptest.NewServer(server)
	t.Cleanup(httpServer.Close)
	return server, "ws" + strings.TrimPrefix(httpServer.URL, "http") + "/"
}

func read(t *testing.T, conn *websocket.Conn) (byte, uint32, []byte) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	kind, data, err := conn.Read(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if kind != websocket.MessageBinary || len(data) < 5 {
		t.Fatalf("unexpected message %v %x", kind, data)
	}
	return data[0], binary.LittleEndian.Uint32(data[1:5]), data[5:]
}

func write(t *testing.T, conn *websocket.Conn, kind byte, id uint32, payload []byte) {
	t.Helper()
	if err := conn.Write(context.Background(), websocket.MessageBinary, packet(kind, id, payload)); err != nil {
		t.Fatal(err)
	}
}

func connectPayload(port uint16, host string) []byte {
	payload := []byte{streamTCP}
	payload = binary.LittleEndian.AppendUint16(payload, port)
	return append(payload, host...)
}

func open(t *testing.T, url string) *websocket.Conn {
	t.Helper()
	conn, _, err := websocket.Dial(context.Background(), url, nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.CloseNow() })
	return conn
}

func TestRelaysTCPStreamToAllowedHost(t *testing.T) {
	_, url := relay(t, upstream(t), nil)
	conn := open(t, url)
	kind, id, payload := read(t, conn)
	if kind != packetContinue || id != 0 || binary.LittleEndian.Uint32(payload) != 128 {
		t.Fatalf("handshake = %x %d %x", kind, id, payload)
	}
	write(t, conn, packetConnect, 1, connectPayload(443, "piston-data.mojang.com"))
	write(t, conn, packetData, 1, []byte("tls\x00\xff"))
	kind, id, payload = read(t, conn)
	if kind != packetData || id != 1 || !bytes.Equal(payload, []byte("echo:tls\x00\xff")) {
		t.Fatalf("data = %x %d %q", kind, id, payload)
	}
	kind, id, payload = read(t, conn)
	if kind != packetClose || id != 1 || payload[0] != closeVoluntary {
		t.Fatalf("close = %x %d %x", kind, id, payload)
	}
}

func TestRefusesOtherHostsPortsAndUDP(t *testing.T) {
	_, url := relay(t, upstream(t), nil)
	conn := open(t, url)
	read(t, conn)
	for id, payload := range map[uint32][]byte{
		1: connectPayload(443, "example.com"),
		2: connectPayload(80, "piston-data.mojang.com"),
		3: append([]byte{0x02, 0xbb, 0x01}, "piston-data.mojang.com"...),
	} {
		write(t, conn, packetConnect, id, payload)
		kind, got, reason := read(t, conn)
		if kind != packetClose || got != id || reason[0] != closeBlocked {
			t.Fatalf("stream %d: %x %d %x", id, kind, got, reason)
		}
	}
}

func TestGrantsCreditAsTheQueueDrains(t *testing.T) {
	target, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer target.Close()
	received := make(chan []byte, 1)
	go func() {
		conn, err := target.Accept()
		if err != nil {
			return
		}
		defer conn.Close()
		data, _ := io.ReadAll(io.LimitReader(conn, 4))
		received <- data
	}()
	_, url := relay(t, target, func(s *Server) { s.Buffer = 4 })
	conn := open(t, url)
	read(t, conn)
	write(t, conn, packetConnect, 7, connectPayload(443, "libraries.minecraft.net"))
	for _, b := range []byte("abcd") {
		write(t, conn, packetData, 7, []byte{b})
	}
	kind, id, payload := read(t, conn)
	if kind != packetContinue || id != 7 || binary.LittleEndian.Uint32(payload) == 0 {
		t.Fatalf("continue = %x %d %x", kind, id, payload)
	}
	if got := <-received; string(got) != "abcd" {
		t.Fatalf("upstream got %q", got)
	}
}

func TestLimitsConnectionsPerSource(t *testing.T) {
	_, url := relay(t, upstream(t), func(s *Server) { s.PerSource = 1 })
	first := open(t, url)
	read(t, first)
	_, response, err := websocket.Dial(context.Background(), url, nil)
	if err == nil || response == nil || response.StatusCode != http.StatusTooManyRequests {
		t.Fatalf("second connection: %v %v", err, response)
	}
}

func TestRejectsBrowserPagesFromOtherOrigins(t *testing.T) {
	_, url := relay(t, upstream(t), nil)
	header := http.Header{"Origin": []string{"https://example.com"}}
	_, response, err := websocket.Dial(context.Background(), url, &websocket.DialOptions{HTTPHeader: header})
	if err == nil || response == nil || response.StatusCode != http.StatusForbidden {
		t.Fatalf("cross-origin connection: %v %v", err, response)
	}
}

func TestPublicAddressFilter(t *testing.T) {
	for address, public := range map[string]bool{
		"151.101.2.132": true, "2a04:4e42::644": true,
		"127.0.0.1": false, "10.0.0.5": false, "192.168.1.1": false, "172.16.0.1": false,
		"169.254.169.254": false, "100.64.0.1": false, "::1": false, "fd00::1": false, "0.0.0.0": false,
	} {
		if got := IsPublic(net.ParseIP(address)); got != public {
			t.Errorf("IsPublic(%s) = %v", address, got)
		}
	}
	if publicOnly("tcp", "127.0.0.1:443", nil) == nil {
		t.Error("loopback destination was allowed")
	}
}
