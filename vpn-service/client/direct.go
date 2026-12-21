package client

import (
	"context"
	"errors"
	"net/netip"
	"net/url"
	"strconv"
	"strings"
	"time"

	"chilllauncher/vpn/protocol"
)

// MTU обоих адаптеров 1280. Снаружи UDP/IPv4 + CV header + GCM tag, всего 1338 байт.
const OuterIPv4Size = protocol.MTU + 20 + 8 + protocol.HeaderSize + 16
const PathTimeout = 15 * time.Second

// DirectEndpoint можно задать при сборке обоих участников через go build -ldflags -X.
// Обычные комнаты всегда подключаются к Endpoint.
var DirectEndpoint = Endpoint

func coordinatorURL(direct bool, configured string) (string, error) {
	if !direct {
		return Endpoint, nil
	}
	u, err := url.Parse(configured)
	if err != nil || u.Scheme != "wss" || u.Hostname() == "" || u.User != nil ||
		strings.ContainsAny(configured, "?#") || strings.HasSuffix(u.Host, ":") {
		return "", errors.New("Некорректный адрес координатора ChillServer. Требуется wss без параметров и логина.")
	}
	if port := u.Port(); port != "" {
		if n, err := strconv.ParseUint(port, 10, 16); err != nil || n == 0 {
			return "", errors.New("Некорректный порт координатора ChillServer")
		}
	}
	return configured, nil
}

// Внутренний запуск на локальном координаторе разрешает только loopback.
// Рабочий URL задаётся константой Endpoint и никогда не включает этот режим.
func loopbackCoordinator(endpoint string) bool {
	u, err := url.Parse(endpoint)
	if err != nil {
		return false
	}
	host, err := netip.ParseAddr(u.Hostname())
	return err == nil && host.IsLoopback()
}
func (e *engine) validEndpoint(ip netip.Addr) bool {
	if e.loopback {
		return ip.Is4() && ip.IsLoopback()
	}
	return ip.Is4() && ip.IsGlobalUnicast() && !ip.IsLoopback()
}

func directNow(p *link) bool {
	return p != nil && p.endpoint != nil && time.Since(p.direct) < 7*time.Second
}
func (e *engine) validate(data []byte, src, dst byte) error {
	if e.cfg.DirectOnly && (e.welcome.Port == 0 || len(data) < 20 || data[9] != 6 || (src != 1 && dst != 1)) {
		return errors.New("ChillServer permits only game TCP")
	}
	if err := protocol.ValidateIP(data, src, dst, e.welcome.Port); err != nil {
		return err
	}
	if e.cfg.DirectOnly && src == 1 {
		// Только ответные TCP-пакеты хоста, в частности SYN+ACK, не отдельный SYN.
		flags := data[int(data[0]&15)*4+13]
		if flags&0x02 != 0 && flags&0x10 == 0 {
			return errors.New("host-initiated TCP not permitted")
		}
	}
	return nil
}
func (e *engine) resumeDeadline(at time.Time) time.Time {
	if !e.cfg.DirectOnly {
		return at.Add(70 * time.Second)
	}
	if e.cfg.CoordinatorTimeout > 0 {
		return at.Add(e.cfg.CoordinatorTimeout)
	}
	return time.Time{}
}
func retryContext(ctx context.Context, deadline time.Time) (context.Context, context.CancelFunc) {
	if deadline.IsZero() {
		return context.WithCancel(ctx)
	}
	return context.WithDeadline(ctx, deadline)
}
func (e *engine) pathError() error {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.pathFailure
}
func (e *engine) watchPath(ctx context.Context, cancel context.CancelFunc) {
	e.watchPathFor(ctx, cancel, PathTimeout, time.Second)
}
func (e *engine) watchPathFor(ctx context.Context, cancel context.CancelFunc, limit, interval time.Duration) {
	last := time.Now()
	tick := time.NewTicker(interval)
	defer tick.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-tick.C:
			e.mu.Lock()
			if directNow(e.links[1]) {
				last = time.Now()
			}
			if time.Since(last) >= limit {
				e.pathFailure = e.pathTimeoutError()
				e.mu.Unlock()
				cancel()
				return
			}
			e.mu.Unlock()
		}
	}
}
