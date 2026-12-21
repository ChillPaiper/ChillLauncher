package client

import (
	"encoding/binary"
	"fmt"
)

func (e *engine) virtualIP(slot byte) string {
	if e.cfg.DirectOnly {
		return fmt.Sprintf("10.100.10.%d", slot)
	}
	return fmt.Sprintf("10.10.0.%d", slot)
}

// Protocol v1 uses a common slot encoding inside authenticated packets.
// Only the CS adapter uses the independent 10.100.10.0/24 subnet. Keep v1
// compatible with previous guests without adding an OS route to their subnet.
// CS accepts only unfragmented IPv4 TCP. Neither slot nor port is changed.
func translateServerTCP(p []byte, toWire bool) bool {
	if len(p) < 40 || p[0]>>4 != 4 || p[9] != 6 {
		return false
	}
	header := int(p[0]&15) * 4
	if header < 20 || header+20 > len(p) || binary.BigEndian.Uint16(p[6:8])&0x3fff != 0 {
		return false
	}
	from, to := [3]byte{10, 100, 10}, [3]byte{10, 10, 0}
	if !toWire {
		from, to = to, from
	}
	if [3]byte(p[12:15]) != from || [3]byte(p[16:19]) != from {
		return false
	}
	// Update the IPv4 header and the TCP pseudoheader by the same address
	// delta. The existing transport checksum still covers the payload.
	var delta uint32
	for _, i := range []int{12, 16} {
		old := binary.BigEndian.Uint32(p[i:])
		copy(p[i:i+3], to[:])
		next := binary.BigEndian.Uint32(p[i:])
		delta += (^old >> 16) + (^old & 0xffff) + (next >> 16) + (next & 0xffff)
	}
	for _, i := range []int{10, header + 16} {
		value := uint32(^binary.BigEndian.Uint16(p[i:])) + delta
		for value > 0xffff {
			value = (value & 0xffff) + (value >> 16)
		}
		binary.BigEndian.PutUint16(p[i:], ^uint16(value))
	}
	return true
}
