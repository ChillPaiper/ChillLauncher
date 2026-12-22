package protocol

import (
	"encoding/binary"
	"testing"
)

func TestServerRoomUpperAddress(t *testing.T) {
	host, _ := NewKey()
	guest, _ := NewKey()
	for _, slot := range []byte{15, 16, 128, 254} {
		tx, err := NewCipher(guest, host.PublicKey().Bytes(), "server-room-example", slot, 1)
		if err != nil {
			t.Fatal(err)
		}
		rx, err := NewCipher(host, guest.PublicKey().Bytes(), "server-room-example", 1, slot)
		if err != nil {
			t.Fatal(err)
		}
		pkt := make([]byte, 40)
		pkt[0] = 0x45
		pkt[9] = 6
		binary.BigEndian.PutUint16(pkt[2:4], 40)
		binary.BigEndian.PutUint16(pkt[20:22], 40000)
		binary.BigEndian.PutUint16(pkt[22:24], 25565)
		copy(pkt[12:20], []byte{10, 10, 0, slot, 10, 10, 0, 1})
		frame, err := tx.Seal(Data, pkt)
		if err != nil {
			t.Fatal(err)
		}
		_, plain, err := rx.Open(frame)
		if err != nil || ValidateIP(plain, slot, 1, 25565) != nil {
			t.Fatal("valid /24 frame rejected", slot, err)
		}
	}
	for _, slot := range []byte{0, 255} {
		if _, err := NewCipher(guest, host.PublicKey().Bytes(), "server-room-example", slot, 1); err == nil {
			t.Fatal("reserved address accepted")
		}
	}
}
