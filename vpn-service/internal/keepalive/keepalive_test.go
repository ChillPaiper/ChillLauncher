package keepalive

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestGamePacketArrivesWhilePongIsMissing(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	peer := make(chan *websocket.Conn, 1)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer conn.CloseNow()
		peer <- conn
		for {
			if _, _, err := conn.Read(ctx); err != nil {
				return
			}
		}
	}))
	defer server.Close()
	pingSeen := make(chan struct{}, 1)
	guest, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), &websocket.DialOptions{
		OnPingReceived: func(context.Context, []byte) bool {
			select {
			case pingSeen <- struct{}{}:
			default:
			}
			return false // Keep reading game data without replying to the ping.
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer guest.CloseNow()
	host := <-peer
	received := make(chan []byte, 1)
	go func() { _, data, _ := guest.Read(ctx); received <- data }()
	failed := make(chan error, 1)
	go Run(ctx, time.Millisecond, 500*time.Millisecond, host.Ping, func(err error) { failed <- err })
	select {
	case <-pingSeen:
	case <-ctx.Done():
		t.Fatal("ping not sent")
	}
	if err := host.Write(ctx, websocket.MessageBinary, []byte("Minecraft packet")); err != nil {
		t.Fatal(err)
	}
	select {
	case data := <-received:
		if string(data) != "Minecraft packet" {
			t.Fatal("packet changed")
		}
	case <-time.After(200 * time.Millisecond):
		t.Fatal("game packet waited for the pong")
	}
	select {
	case err := <-failed:
		if err == nil {
			t.Fatal("missing pong was not detected")
		}
	case <-ctx.Done():
		t.Fatal("unresponsive connection was not detected")
	}
}
