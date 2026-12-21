//go:build !linux

package client

import (
	"net"
	"net/netip"
)

func useRoomGateway(*net.UDPConn, netip.Addr) bool { return false }
