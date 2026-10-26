// chill-wisp-smoke downloads the Minecraft version manifest through a WISP
// relay, the same way the launcher's GUST mode does: TLS to Mojang inside a
// WISP TCP stream. Used to verify a relay after deployment.
//
//	go run ./cmd/chill-wisp-smoke -endpoint wss://wisp.chillpaiper.ru/
package main

import (
	"context"
	"encoding/binary"
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"sync"
	"time"

	"github.com/coder/websocket"
)

const manifest = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"

func main() {
	endpoint := flag.String("endpoint", "ws://127.0.0.1:9090/", "WISP relay")
	flag.Parse()
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute)
	defer cancel()
	client := &http.Client{Transport: &http.Transport{
		DialContext: func(ctx context.Context, _, address string) (net.Conn, error) {
			return dial(ctx, *endpoint, address)
		},
		DisableKeepAlives: true,
	}}
	started := time.Now()
	request, _ := http.NewRequestWithContext(ctx, http.MethodGet, manifest, nil)
	response, err := client.Do(request)
	if err != nil {
		log.Fatal(err)
	}
	defer response.Body.Close()
	size, err := io.Copy(io.Discard, response.Body)
	if err != nil || response.StatusCode != http.StatusOK {
		log.Fatalf("status %d, %d bytes: %v", response.StatusCode, size, err)
	}
	fmt.Printf("ok: %d bytes in %s\n", size, time.Since(started).Round(time.Millisecond))
}

// stream is one WISP TCP stream exposed as a net.Conn.
type stream struct {
	conn     *websocket.Conn
	ctx      context.Context
	pending  []byte
	mu       sync.Mutex
	credit   uint32
	granted  chan struct{}
	incoming chan []byte
	done     chan struct{}
	once     sync.Once
}

func dial(ctx context.Context, endpoint, address string) (net.Conn, error) {
	host, port, err := net.SplitHostPort(address)
	if err != nil || port != "443" {
		return nil, errors.New("only port 443 is relayed")
	}
	conn, _, err := websocket.Dial(ctx, endpoint, nil)
	if err != nil {
		return nil, err
	}
	conn.SetReadLimit(1 << 20)
	kind, data, err := conn.Read(ctx)
	if err != nil || kind != websocket.MessageBinary || len(data) != 9 || data[0] != 0x03 {
		conn.CloseNow()
		return nil, errors.New("WISP v1 handshake failed")
	}
	s := &stream{
		conn: conn, ctx: context.Background(), credit: binary.LittleEndian.Uint32(data[5:]),
		granted: make(chan struct{}, 1), incoming: make(chan []byte, 256), done: make(chan struct{}),
	}
	connect := binary.LittleEndian.AppendUint32([]byte{0x01}, 1) // CONNECT, stream 1
	connect = append(connect, 0x01)                              // TCP
	connect = binary.LittleEndian.AppendUint16(connect, 443)
	connect = append(connect, host...)
	if err := conn.Write(ctx, websocket.MessageBinary, connect); err != nil {
		conn.CloseNow()
		return nil, err
	}
	go s.readLoop()
	return s, nil
}

func (s *stream) readLoop() {
	defer s.Close()
	for {
		_, data, err := s.conn.Read(s.ctx)
		if err != nil || len(data) < 5 {
			return
		}
		if binary.LittleEndian.Uint32(data[1:5]) != 1 {
			continue
		}
		switch data[0] {
		case 0x02:
			select {
			case s.incoming <- data[5:]:
			case <-s.done:
				return
			}
		case 0x03:
			s.mu.Lock()
			s.credit = binary.LittleEndian.Uint32(data[5:])
			s.mu.Unlock()
			select {
			case s.granted <- struct{}{}:
			default:
			}
		case 0x04:
			if len(data) > 5 && data[5] != 0x02 { // 0x02 is a normal close
				fmt.Fprintf(os.Stderr, "relay closed the stream, reason 0x%02x\n", data[5])
			}
			return
		}
	}
}

func (s *stream) Read(p []byte) (int, error) {
	if len(s.pending) == 0 {
		select {
		case chunk := <-s.incoming:
			s.pending = chunk
		case <-s.done:
			select {
			case chunk := <-s.incoming:
				s.pending = chunk
			default:
				return 0, io.EOF
			}
		}
	}
	n := copy(p, s.pending)
	s.pending = s.pending[n:]
	return n, nil
}

func (s *stream) Write(p []byte) (int, error) {
	for {
		s.mu.Lock()
		if s.credit > 0 {
			s.credit--
			s.mu.Unlock()
			break
		}
		s.mu.Unlock()
		select {
		case <-s.granted:
		case <-s.done:
			return 0, net.ErrClosed
		}
	}
	frame := binary.LittleEndian.AppendUint32([]byte{0x02}, 1)
	if err := s.conn.Write(s.ctx, websocket.MessageBinary, append(frame, p...)); err != nil {
		return 0, err
	}
	return len(p), nil
}

func (s *stream) Close() error {
	s.once.Do(func() {
		close(s.done)
		s.conn.Close(websocket.StatusNormalClosure, "")
	})
	return nil
}

func (s *stream) LocalAddr() net.Addr              { return &net.TCPAddr{} }
func (s *stream) RemoteAddr() net.Addr             { return &net.TCPAddr{} }
func (s *stream) SetDeadline(time.Time) error      { return nil }
func (s *stream) SetReadDeadline(time.Time) error  { return nil }
func (s *stream) SetWriteDeadline(time.Time) error { return nil }
