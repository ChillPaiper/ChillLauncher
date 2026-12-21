package client

import (
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"chilllauncher/vpn/broker"
	"github.com/coder/websocket"
)

func TestRoomRecoveryOnlyOnOfficialCoordinator(t *testing.T) {
	const private = "wss://private.example/vpn/v1/rooms"
	if got := routesFor(private); len(got) != 1 || got[0] != (roomRoute{private, false}) {
		t.Fatal("custom coordinator must not leak its session")
	}
	routes := routesFor(Endpoint)
	if len(routes) != 3 || routes[0].origin || routes[1].endpoint != Endpoint || routes[2] != (roomRoute{backupEndpoint, true}) {
		t.Fatal("missing recovery route")
	}
	for _, r := range routes {
		c := r.client()
		if c.CheckRedirect(nil, nil) != http.ErrUseLastResponse {
			t.Fatal("redirect allowed")
		}
		if !r.origin {
			continue
		}
		tr := c.Transport.(*http.Transport)
		if tr.Proxy != nil || (tr.TLSClientConfig != nil && tr.TLSClientConfig.InsecureSkipVerify) {
			t.Fatal("untrusted origin transport")
		}
		if conn, err := tr.DialContext(context.Background(), "tcp", "untrusted.example:443"); err == nil {
			conn.Close()
			t.Fatal("unexpected target allowed")
		}
	}
}

func TestOrdinaryCreateAfterGatewayTimeout(t *testing.T) {
	var attempts atomic.Int32
	bad := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		attempts.Add(1)
		w.WriteHeader(522)
	}))
	defer bad.Close()
	good := httptest.NewServer(broker.New(3480))
	defer good.Close()
	route := func(s *httptest.Server) roomRoute {
		return roomRoute{"ws" + strings.TrimPrefix(s.URL, "http") + "/vpn/v1/rooms", false}
	}
	var selected roomRoute
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	conn, err := selected.connect(ctx, []roomRoute{route(bad), route(good)})
	if err != nil {
		t.Fatal(err)
	}
	defer conn.CloseNow()
	if selected != route(good) || attempts.Load() != 1 {
		t.Fatal("no failover")
	}
	msg := `{"type":"create","public":"` + ticketKey(t) + `","profile":{"provider":"microsoft","nickname":"Tester"}}`
	if err := conn.Write(ctx, websocket.MessageText, []byte(msg)); err != nil {
		t.Fatal(err)
	}
	_, data, err := conn.Read(ctx)
	if err != nil || !strings.Contains(string(data), `"type":"welcome"`) {
		t.Fatalf("no welcome: %v", err)
	}
	next, err := selected.connect(ctx, []roomRoute{route(bad), route(good)})
	if err != nil {
		t.Fatal(err)
	}
	defer next.CloseNow()
	if attempts.Load() != 1 {
		t.Fatal("resume did not prefer the working route")
	}
}

type backupTransport func(*http.Request) (*http.Response, error)

func (b backupTransport) RoundTrip(req *http.Request) (*http.Response, error) { return b(req) }
func TestRecoveryHealth(t *testing.T) {
	if !strings.Contains(publicError(errors.Join(&net.OpError{Op: "remote error", Err: errors.New("tls: internal error")}, roomHTTPError(502))).Error(), "TLS") {
		t.Fatal("TLS error hidden by fallback response")
	}
	for _, tc := range []struct {
		body  string
		valid bool
	}{
		{`{"ok":true,"protocol":1,"subnet":"10.10.0.0/28"}`, true},
		{`{"ok":true}`, false},
		{`<html>other service</html>`, false},
	} {
		client := &http.Client{Transport: backupTransport(func(r *http.Request) (*http.Response, error) {
			if r.Method != "GET" || r.URL.String() != "https://download.chillpaiper.ru/chill-rooms/vpn/v1/health" {
				t.Fatal(r.URL)
			}
			return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(tc.body))}, nil
		})}
		if err := checkBackup(context.Background(), client); (err == nil) != tc.valid {
			t.Fatal(tc.body, err)
		}
	}
	if !strings.Contains(publicError(errors.Join(roomHTTPError(522), errors.New("private"))).Error(), "HTTP 522") {
		t.Fatal("HTTP status hidden")
	}
}
