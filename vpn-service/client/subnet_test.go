package client

import (
	"bytes"
	"encoding/binary"
	"testing"
)

func testChecksum(p []byte) uint16 {
	var n uint32
	for len(p) >= 2 {
		n += uint32(binary.BigEndian.Uint16(p))
		p = p[2:]
	}
	if len(p) > 0 {
		n += uint32(p[0]) << 8
	}
	for n > 65535 {
		n = (n >> 16) + (n & 65535)
	}
	return ^uint16(n)
}

func TestIndependentServerSubnet(t *testing.T) {
	a, b := engine{}, engine{cfg: Config{DirectOnly: true}}
	if a.virtualIP(1) != "10.10.0.1" || b.virtualIP(1) != "10.100.10.1" || b.virtualIP(254) != "10.100.10.254" {
		t.Fatal("overlapping adapters")
	}
	for _, size := range []int{40, 61, 1280} {
		for _, pair := range [][2]byte{{2, 1}, {1, 254}} {
			p := make([]byte, size)
			copy(p, packet(pair[0], pair[1]))
			copy(p[12:20], []byte{10, 100, 10, pair[0], 10, 100, 10, pair[1]})
			p[8] = 64
			p[32] = 0x50
			p[33] = 0x12
			binary.BigEndian.PutUint16(p[2:], uint16(size))
			tcp := func() uint16 {
				pseudo := append(append([]byte{}, p[12:20]...), 0, 6, byte((size-20)>>8), byte(size-20))
				return testChecksum(append(pseudo, p[20:]...))
			}
			binary.BigEndian.PutUint16(p[10:], testChecksum(p[:20]))
			binary.BigEndian.PutUint16(p[36:], tcp())
			original := bytes.Clone(p)
			if !translateServerTCP(p, true) || tcp() != 0 || testChecksum(p[:20]) != 0 || p[13] != 10 || p[14] != 0 {
				t.Fatal("bad v1 packet")
			}
			if translateServerTCP(p, true) {
				t.Fatal("ordinary packet forwarded to CS")
			}
			if !translateServerTCP(p, false) || !bytes.Equal(p, original) {
				t.Fatal("TCP round trip changed")
			}
			p[9] = 1
			if translateServerTCP(p, true) {
				t.Fatal("non-game protocol accepted")
			}
		}
	}
	if lanPort("[MOTD]ChillServer · test1[/MOTD][AD]40321[/AD]") != 0 {
		t.Fatal("CS advertised as local game")
	}
}
