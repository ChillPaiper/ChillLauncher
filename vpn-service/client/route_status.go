package client

import (
	"errors"
	"net/netip"
	"time"
)

var sharedSpace = netip.MustParsePrefix("100.64.0.0/10")

func usableInternet(ip netip.Addr) bool {
	ip = ip.Unmap()
	return ip.Is4() && ip.IsGlobalUnicast() && !ip.IsPrivate() && !sharedSpace.Contains(ip)
}

// The two failure cases are distinct. A missing binding usually points to
// blocked UDP, a private binding to the coordinator seeing a tunnel address.
// Only emit the classification, never endpoint addresses or room secrets.
// Caller holds e.mu.
func (e *engine) routeStatus() string {
	if !e.ownEndpoint.IsValid() {
		if !e.routeStarted.IsZero() && time.Since(e.routeStarted) >= 6*time.Second {
			return "missing"
		}
		return ""
	}
	if !usableInternet(e.ownEndpoint.Addr()) {
		return "private"
	}
	if e.directRoute {
		return "direct"
	}
	return "public"
}

func (e *engine) pathTimeoutError() error {
	host := e.links[1]
	switch {
	case host == nil || host.offline:
		return errors.New("Хозяин комнаты отключился. Дождись его возвращения и введи код ещё раз.")
	case host.wan == nil:
		return errors.New("Код принят. Координатор не получил сетевой адрес хоста. Проверь доступ к UDP 3480 на хосте.")
	case !usableInternet(host.wan.AddrPort().Addr()):
		return errors.New("Код принят. Координатор видит только внутренний адрес хоста. Попроси владельца проверить VPN и обновить модуль комнат.")
	case !e.ownEndpoint.IsValid():
		return errors.New("Код принят. Координатор не получил твой сетевой адрес. Проверь доступ к UDP 3480.")
	case !usableInternet(e.ownEndpoint.Addr()):
		return errors.New("Координатор видит только твой внутренний адрес. Проверь VPN на этом компьютере.")
	default:
		return errors.New("Оба адреса получены, но прямая связь не установлена. Проверь UDP, VPN и брандмауэр у обоих участников.")
	}
}
