package adapter

import (
	"net/netip"

	"chilllauncher/vpn/protocol"
)

const Alias = "ChillAdapter"

func network(server bool) netip.Prefix {
	if server {
		return netip.MustParsePrefix("10.100.10.0/24")
	}
	return netip.MustParsePrefix("10.10.0.0/28")
}

func address(slot byte, server bool) netip.Prefix {
	pool := network(server)
	ip := pool.Addr().As4()
	ip[3] = slot
	return netip.PrefixFrom(netip.AddrFrom4(ip), pool.Bits())
}

func validSlot(slot int, serverGuest bool) bool {
	if serverGuest {
		return slot >= 2 && slot <= protocol.Participants
	}
	return slot >= 1 && slot <= protocol.LegacyParticipants
}
