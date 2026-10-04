package protocol

import (
	"encoding/binary"
	"testing"
)

func pair(t *testing.T) (*Cipher, *Cipher) {
	a, e := NewKey()
	if e != nil {
		t.Fatal(e)
	}
	b, _ := NewKey()
	x, e := NewCipher(a, b.PublicKey().Bytes(), "room-unique-identifier", 1, 2)
	if e != nil {
		t.Fatal(e)
	}
	y, e := NewCipher(b, a.PublicKey().Bytes(), "room-unique-identifier", 2, 1)
	if e != nil {
		t.Fatal(e)
	}
	return x, y
}
func TestPacketsArePrivateAuthenticatedAndReplayProtected(t *testing.T) {
	a, b := pair(t)
	f, _ := a.Seal(Data, []byte("secret game traffic"))
	_, p, e := b.Open(f)
	if e != nil || string(p) != "secret game traffic" {
		t.Fatal(e)
	}
	if _, _, e = b.Open(f); e == nil {
		t.Fatal("replay accepted")
	}
	tampered, _ := a.Seal(Data, []byte("next"))
	tampered[len(tampered)-1] ^= 1
	if _, _, e = b.Open(tampered); e == nil {
		t.Fatal("tampered ciphertext accepted")
	}
	if _, _, e = a.Open(f); e == nil {
		t.Fatal("reflected direction accepted")
	}
}
func TestForgedCounterDoesNotAdvanceReplayWindow(t *testing.T) {
	a, b := pair(t)
	first, _ := a.Seal(Probe, nil)
	forged := append([]byte(nil), first...)
	binary.BigEndian.PutUint64(forged[6:14], 999999999)
	if _, _, e := b.Open(forged); e == nil {
		t.Fatal("forged packet accepted")
	}
	if _, _, e := b.Open(first); e != nil {
		t.Fatal("forged counter blocked authentic packet", e)
	}
}
func TestOutOfOrderPacketsAcceptedExactlyOnce(t *testing.T) {
	a, b := pair(t)
	one, _ := a.Seal(Data, []byte("1"))
	two, _ := a.Seal(Data, []byte("2"))
	if _, _, e := b.Open(two); e != nil {
		t.Fatal(e)
	}
	if _, _, e := b.Open(one); e != nil {
		t.Fatal(e)
	}
	if _, _, e := b.Open(one); e == nil {
		t.Fatal("replay accepted")
	}
}
func TestRoomPolicyBlocksInternetOtherServicesAndSpoofing(t *testing.T) {
	p := make([]byte, 40)
	p[0] = 0x45
	binary.BigEndian.PutUint16(p[2:4], 40)
	p[9] = 6
	copy(p[12:20], []byte{10, 10, 0, 2, 10, 10, 0, 1})
	binary.BigEndian.PutUint16(p[20:22], 40000)
	binary.BigEndian.PutUint16(p[22:24], 25565)
	if e := ValidateIP(p, 2, 1, 25565); e != nil {
		t.Fatal(e)
	}
	binary.BigEndian.PutUint16(p[22:24], 445)
	if ValidateIP(p, 2, 1, 25565) == nil {
		t.Fatal("SMB exposed")
	}
	binary.BigEndian.PutUint16(p[22:24], 25565)
	p[15] = 3
	if ValidateIP(p, 2, 1, 25565) == nil {
		t.Fatal("source spoofing permitted")
	}
	p[15] = 2
	p[16] = 8
	if ValidateIP(p, 2, 1, 25565) == nil {
		t.Fatal("internet traffic permitted")
	}
}

func TestPortlessRoomAllowsActualGamePortAndBlocksSystemServices(t *testing.T) {
	p := make([]byte, 40)
	p[0] = 0x45
	p[9] = 6
	binary.BigEndian.PutUint16(p[2:4], 40)
	copy(p[12:20], []byte{10, 10, 0, 2, 10, 10, 0, 1})
	binary.BigEndian.PutUint16(p[20:22], 40000)
	for _, port := range []uint16{1212, 1488, 25565, 51004} {
		binary.BigEndian.PutUint16(p[22:24], port)
		if err := ValidateIP(p, 2, 1, 0); err != nil {
			t.Fatal(port, err)
		}
	}
	for _, port := range []uint16{0, 135, 139, 445, 3389, 5985, 5986} {
		binary.BigEndian.PutUint16(p[22:24], port)
		if ValidateIP(p, 2, 1, 0) == nil {
			t.Fatal("system service exposed", port)
		}
	}
	p[19] = 3
	binary.BigEndian.PutUint16(p[22:24], 1488)
	if ValidateIP(p, 2, 3, 0) == nil {
		t.Fatal("guest service exposed")
	}
}
