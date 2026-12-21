//go:build linux

package client

import (
	"encoding/binary"
	"golang.org/x/sys/unix"
	"net"
	"net/netip"
	"os"
	"strconv"
	"strings"
)

// An IPv4 default route via an active Ethernet/Wi-Fi gateway is a candidate
// only if the broker reported an address assigned to a local tunnel.
func gatewayDevice(table string, eligible map[string]int) int {
	index, best := 0, uint64(1<<32)
	for _, line := range strings.Split(table, "\n") {
		f := strings.Fields(line)
		if len(f) < 8 || f[1] != "00000000" || f[7] != "00000000" || f[2] == "00000000" || eligible[f[0]] <= 0 {
			continue
		}
		flags, err := strconv.ParseUint(f[3], 16, 32)
		if err != nil || flags&3 != 3 || flags&0x200 != 0 {
			continue
		}
		metric, err := strconv.ParseUint(f[6], 10, 32)
		if err == nil && metric < best {
			best = metric
			index = eligible[f[0]]
		}
	}
	return index
}

func roomEgress(observed netip.Addr) int {
	devices, err := net.Interfaces()
	if err != nil {
		return 0
	}
	eligible := make(map[string]int)
	tunnel := false
	for _, dev := range devices {
		if dev.Flags&net.FlagUp == 0 || dev.Flags&net.FlagLoopback != 0 {
			continue
		}
		addrs, _ := dev.Addrs()
		for _, a := range addrs {
			p, err := netip.ParsePrefix(a.String())
			if err != nil || !p.Addr().Is4() {
				continue
			}
			if dev.Flags&net.FlagPointToPoint != 0 || len(dev.HardwareAddr) == 0 {
				if p.Addr() == observed {
					tunnel = true
				}
			} else if dev.Flags&net.FlagBroadcast != 0 && p.Addr().IsGlobalUnicast() {
				eligible[dev.Name] = dev.Index
			}
		}
	}
	if !tunnel {
		return 0
	}
	routes, err := os.ReadFile("/proc/net/route")
	if err != nil {
		return 0
	}
	return gatewayDevice(string(routes), eligible)
}

// Select the output interface on this UDP socket only. The system routes,
// other sockets, inbound interfaces and the HTTPS connection are untouched.
func useRoomGateway(sock *net.UDPConn, observed netip.Addr) bool {
	idx := roomEgress(observed)
	if idx == 0 {
		return false
	}
	raw, err := sock.SyscallConn()
	if err != nil {
		return false
	}
	var n [4]byte
	binary.BigEndian.PutUint32(n[:], uint32(idx))
	var setErr error
	err = raw.Control(func(fd uintptr) {
		setErr = unix.SetsockoptInt(int(fd), unix.IPPROTO_IP, unix.IP_UNICAST_IF, int(binary.NativeEndian.Uint32(n[:])))
	})
	return err == nil && setErr == nil
}
