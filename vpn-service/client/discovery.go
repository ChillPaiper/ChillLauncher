package client

import (
	"chilllauncher/vpn/protocol"
	"context"
	"net"
	"strconv"
	"strings"
	"time"
)

// Minecraft broadcasts the open world's real port, including randomly assigned LAN ports.
func lanPort(data string) uint16 {
	// Do not publish our own concurrent ChillServer connection as the host's world.
	if strings.HasPrefix(data, "[MOTD]ChillServer · ") {
		return 0
	}
	start := strings.Index(data, "[AD]")
	end := strings.Index(data, "[/AD]")
	if start < 0 || end <= start+4 {
		return 0
	}
	p, err := strconv.ParseUint(data[start+4:end], 10, 16)
	if err != nil || !protocol.ValidGamePort(uint16(p)) {
		return 0
	}
	return uint16(p)
}

func localAnnouncement(ip net.IP) bool {
	if ip.IsLoopback() {
		return true
	}
	addresses, _ := net.InterfaceAddrs()
	for _, address := range addresses {
		if own, _, err := net.ParseCIDR(address.String()); err == nil && own.Equal(ip) {
			return true
		}
	}
	return false
}

func (e *engine) discoverWorld(ctx context.Context) {
	announcements := make(chan uint16, 8)
	if conn, err := net.ListenMulticastUDP("udp4", nil, &net.UDPAddr{IP: net.ParseIP("224.0.2.60"), Port: 4445}); err == nil {
		defer conn.Close()
		go func() {
			buffer := make([]byte, 1024)
			for {
				_ = conn.SetReadDeadline(time.Now().Add(time.Second))
				n, from, err := conn.ReadFromUDP(buffer)
				if ctx.Err() != nil {
					return
				}
				if err != nil || !localAnnouncement(from.IP) {
					continue
				}
				if port := lanPort(string(buffer[:n])); port != 0 {
					select {
					case announcements <- port:
					default:
					}
				}
			}
		}()
	}
	ticker := time.NewTicker(2 * time.Second)
	defer ticker.Stop()
	var lan uint16
	var seen, scanned time.Time
	var dedicated uint16
	for {
		select {
		case <-ctx.Done():
			return
		case port := <-announcements:
			lan, seen = port, time.Now()
		case <-ticker.C:
			if time.Since(scanned) > 8*time.Second {
				dedicated = listeningJavaPort(ctx)
				if !protocol.ValidGamePort(dedicated) {
					dedicated = 0
				}
				scanned = time.Now()
			}
		}
		port := dedicated
		if time.Since(seen) < 12*time.Second {
			port = lan
		}
		e.mu.Lock()
		current, reconnecting := e.worldPort, e.reconnecting
		e.mu.Unlock()
		if current != port && !reconnecting {
           if fw,ok:=e.device.(interface{SetWorldPort(uint16)error});ok {
                if err:=fw.SetWorldPort(port); err!=nil {continue}
           }
			select {
			case e.controls <- port:
			default:
			}
		}
	}
}
