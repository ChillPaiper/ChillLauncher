package client

import (
	"bytes"
	"context"
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strings"
	"time"

	"chilllauncher/vpn/broker"
	"github.com/coder/websocket"
)

// The fallback is a dedicated route on CL's existing Caddy host. There is
// no caller-supplied target, no fallback on custom deployments and no redirect.
const backupEndpoint = "wss://download.chillpaiper.ru/chill-rooms/vpn/v1/rooms"

type roomRoute struct {
	endpoint string
	origin   bool
}

func routesFor(endpoint string) []roomRoute {
	routes := []roomRoute{{endpoint, false}}
	if endpoint == Endpoint {
		routes = append(routes, roomRoute{Endpoint, true}, roomRoute{backupEndpoint, true})
	}
	return routes
}

func (r roomRoute) client() *http.Client {
	c := &http.Client{CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	if !r.origin {
		return c
	}
	t := http.DefaultTransport.(*http.Transport).Clone()
	t.Proxy = nil
	t.ForceAttemptHTTP2 = false
	t.DialContext = func(ctx context.Context, network, address string) (net.Conn, error) {
		if !(r.endpoint == Endpoint && address == "rooms.chillpaiper.ru:443" ||
			r.endpoint == backupEndpoint && address == "download.chillpaiper.ru:443") {
			return nil, errors.New("unexpected room origin")
		}
		// Only the TCP destination changes. net/http still validates the
		// certificate against the URL hostname, including SNI.
		return (&net.Dialer{Timeout: 3 * time.Second, KeepAlive: 15 * time.Second}).DialContext(ctx, network, OriginIP+":443")
	}
	c.Transport = t
	return c
}

type roomHTTPError int

func (code roomHTTPError) Error() string { return fmt.Sprintf("rooms HTTP %d", code) }

// Confirm Caddy's extra path is installed before sending any profile/session.
func checkBackup(ctx context.Context, c *http.Client) error {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet,
		"https://download.chillpaiper.ru/chill-rooms/vpn/v1/health", nil)
	if err != nil {
		return err
	}
	resp, err := c.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return roomHTTPError(resp.StatusCode)
	}
	var status struct {
		OK       bool
		Protocol int
		Subnet   string
	}
	if json.NewDecoder(io.LimitReader(resp.Body, 1024)).Decode(&status) != nil ||
		!status.OK || status.Protocol != 1 || status.Subnet != "10.10.0.0/28" {
		return errors.New("unexpected room health response")
	}
	return nil
}

func (r roomRoute) dial(ctx context.Context) (*websocket.Conn, error) {
	c := r.client()
	if r.origin {
		defer c.CloseIdleConnections()
	}
	if r.endpoint == backupEndpoint {
		if err := checkBackup(ctx, c); err != nil {
			return nil, err
		}
	}
	conn, resp, err := websocket.Dial(ctx, r.endpoint, &websocket.DialOptions{HTTPClient: c})
	if err != nil && resp != nil && resp.StatusCode != http.StatusSwitchingProtocols {
		return nil, roomHTTPError(resp.StatusCode)
	}
	return conn, err
}

// Retry only the transport handshake, never replay a create/join frame.
// Prefer the last working route on resume. A failed operation cannot change it.
func (selected *roomRoute) connect(ctx context.Context, routes []roomRoute) (*websocket.Conn, error) {
	for i, r := range routes {
		if r == *selected {
			routes[0], routes[i] = r, routes[0]
			break
		}
	}
	var failures []error
	for i, r := range routes {
		if ctx.Err() != nil {
			break
		}
		timeout := 12 * time.Second
		if i+1 < len(routes) {
			timeout = 2500 * time.Millisecond
		}
		attempt, cancel := context.WithTimeout(ctx, timeout)
		conn, err := r.dial(attempt)
		cancel()
		if err == nil {
			*selected = r
			return conn, nil
		}
		failures = append(failures, err)
		if errors.Is(err, roomHTTPError(http.StatusTooManyRequests)) {
			break
		}
	}
	return nil, errors.Join(append(failures, ctx.Err())...)
}

func (r roomRoute) leaveRoom(message broker.Join) {
	u, err := url.Parse(r.endpoint)
	if err != nil || u.Scheme != "wss" || !strings.HasSuffix(u.Path, "/vpn/v1/rooms") ||
		(r.endpoint != Endpoint && r.endpoint != DirectEndpoint && r.endpoint != backupEndpoint) {
		return
	}
	u.Scheme, u.Path = "https", strings.TrimSuffix(u.Path, "rooms")+"leave"
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	data, _ := json.Marshal(message)
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, u.String(), bytes.NewReader(data))
	if err != nil {
		return
	}
	req.Header.Set("Content-Type", "application/json")
	c := r.client()
	if r.origin {
		defer c.CloseIdleConnections()
	}
	resp, err := c.Do(req)
	if err == nil {
		resp.Body.Close()
	}
}

func networkError(e error) error {
	var code roomHTTPError
	var cert *tls.CertificateVerificationError
	var dns *net.DNSError
	var op *net.OpError
	switch {
	case errors.Is(e, roomHTTPError(429)):
		return errors.New("Слишком много попыток входа в комнату. Подожди минуту.")
	case errors.As(e, &cert):
		return errors.New("Не удалось проверить сертификат сервера комнат. Проверь дату и время.")
	case errors.As(e, &op) && op.Op == "remote error" && strings.HasPrefix(op.Err.Error(), "tls:"):
		return errors.New("Сервер комнат отклонил защищённое соединение (TLS). Попробуй позже.")
	case errors.As(e, &code):
		return fmt.Errorf("Сервис комнат недоступен (HTTP %d). Попробуй позже.", code)
	case errors.Is(e, context.DeadlineExceeded):
		return errors.New("Сервер комнат не ответил вовремя. Попробуй позже.")
	case errors.As(e, &dns):
		return errors.New("Не удалось определить адрес сервера комнат. Проверь DNS.")
	default:
		return errors.New("Не удалось подключиться к сервису комнат по HTTPS. Попробуй позже.")
	}
}
