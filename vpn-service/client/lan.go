package client

import (
	"context"
	"net"
	"net/netip"
	"time"

	"chilllauncher/vpn/protocol"
)

// Hosts use one predictable port for LAN discovery. No port forwarding is
// necessary. A busy port must not prevent a normal Internet connection.
const lanProbePort = 29361

type lanNetwork struct {
	prefix    netip.Prefix
	broadcast netip.Addr
}

func localNetwork(addr netip.Addr, bits int) (lanNetwork, bool) {
	if !addr.Is4() || !addr.IsPrivate() || bits < 8 || bits > 30 {
		return lanNetwork{}, false
	}
	prefix := netip.PrefixFrom(addr, bits).Masked()
	ip := addr.As4()
	mask := net.CIDRMask(bits, 32)
	for i := range ip {
		ip[i] |= ^mask[i]
	}
	last := netip.AddrFrom4(ip)
	if !prefix.Addr().IsPrivate() || !last.IsPrivate() || addr == last || addr == prefix.Addr() ||
		netip.MustParsePrefix("10.10.0.0/24").Contains(addr) || netip.MustParsePrefix("10.100.10.0/24").Contains(addr) {
		return lanNetwork{}, false
	}
	return lanNetwork{prefix, last}, true
}

func localNetworks() []lanNetwork {
	var result []lanNetwork
	seen := map[netip.Addr]bool{}
	interfaces, _ := net.Interfaces()
	for _, ifc := range interfaces {
		const required = net.FlagUp | net.FlagBroadcast
		if ifc.Flags&required != required || ifc.Flags&(net.FlagLoopback|net.FlagPointToPoint) != 0 || len(ifc.HardwareAddr) == 0 {
			continue
		}
		addresses, _ := ifc.Addrs()
		for _, address := range addresses {
			subnet, ok := address.(*net.IPNet)
			if !ok {
				continue
			}
			ip, ok := netip.AddrFromSlice(subnet.IP)
			if !ok {
				continue
			}
			bits, total := subnet.Mask.Size()
			if total != 32 {
				continue
			}
			item, ok := localNetwork(ip.Unmap(), bits)
			if ok && !seen[item.broadcast] {
				result = append(result, item)
				seen[item.broadcast] = true
			}
		}
	}
	return result
}

func (e *engine) listenUDP() (*net.UDPConn, error) {
	if !e.loopback {
		e.lans = localNetworks()
		if e.welcome.Slot == 1 && len(e.lans) > 0 {
			if sock, err := net.ListenUDP("udp4", &net.UDPAddr{Port: lanProbePort}); err == nil {
				return sock, nil
			}
		}
	}
	return net.ListenUDP("udp4", &net.UDPAddr{})
}

func sameAddress(left, right *net.UDPAddr) bool {
	return left != nil && right != nil && left.Port == right.Port && left.IP.Equal(right.IP)
}

// No keys, codes, profiles or game packets are broadcast. Only a guest sends
// an authenticated empty probe for slot 1, never a guest-to-guest broadcast.
func (e *engine) probePeer(ctx context.Context, slot byte) {
	e.mu.Lock()
	p := e.links[slot]
	if p == nil {
		e.mu.Unlock()
		return
	}
	direct := directNow(p)
	canDiscover := !e.reconnecting && !p.offline
	if !canDiscover && !direct {
		e.mu.Unlock()
		return
	}
	addr := p.endpoint
	if !direct && p.wan != nil {
		addr = p.wan
	}
	discover := canDiscover && slot == 1 && (!direct || (!p.local && time.Since(p.joined) < 8*time.Second))
	e.mu.Unlock()
	if ctx.Err() != nil {
		return
	}
	// A public broker can observe an address internal to its own VPN.
	// Never direct probes to an unrelated private host on the guest network.
	if addr != nil && (direct || e.loopback || usableInternet(addr.AddrPort().Addr()) || e.localPeer(slot, addr)) {
		e.control(p, protocol.Probe, addr)
	}
	if discover {
		for _, lan := range e.lans {
			e.control(p, protocol.Probe, net.UDPAddrFromAddrPort(netip.AddrPortFrom(lan.broadcast, lanProbePort)))
		}
	}
}

func (e *engine) control(p *link, kind byte, target *net.UDPAddr) {
	frame, err := p.cipher.Seal(kind, nil)
	if err == nil {
		_, _ = e.udp.WriteToUDP(frame, target)
	}
}

func (e *engine) localPeer(src byte, from *net.UDPAddr) bool {
	if e.welcome.Slot != 1 && (src != 1 || from.Port != lanProbePort) {
		return false
	}
	ip := from.AddrPort().Addr().Unmap()
	for _, lan := range e.lans {
		if lan.prefix.Contains(ip) && ip != lan.prefix.Addr() && ip != lan.broadcast {
			return true
		}
	}
	return false
}

// Called under e.mu, both before authentication and before applying the
// result. Only the currently confirmed address may deliver game packets.
func (e *engine) allowedSource(p *link, src, kind byte, from *net.UDPAddr) bool {
	if p == nil || from == nil || from.Port == 0 {
		return false
	}
	if kind == protocol.Data || p.offline || e.reconnecting {
		return sameAddress(p.endpoint, from) && directNow(p)
	}
	if sameAddress(p.endpoint, from) || sameAddress(p.wan, from) {
		return true
	}
	if kind == protocol.Probe {
		// Some NATs assign a different UDP port per destination. Only
		// authenticate empty probes on a second port of the same public IP.
		// Unicast confirmation is required before switching the data path.
		return e.localPeer(src, from) || (p.wan != nil && p.wan.IP.Equal(from.IP) && (usableInternet(from.AddrPort().Addr()) || e.loopback && from.IP.IsLoopback()))
	}
	return kind == protocol.Ack && sameAddress(p.candidate, from) && time.Since(p.lastProbe) < 4*time.Second
}
