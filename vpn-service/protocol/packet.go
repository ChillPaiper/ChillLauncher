// Package protocol authenticates room packets and restricts them to the room
// subnet. Packet keys are derived from ephemeral X25519 keys for each peer pair.
package protocol

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/ecdh"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"fmt"
	"math"
	"sync"
)

const HeaderSize = 14
const MTU = 1280
const MaxFrame = HeaderSize + MTU + 16

// Existing launcher-only rooms keep their 14-address limit. Persistent
// server rooms reserve .0 for the subnet and .255 for broadcast.
const LegacyParticipants = 14
const Participants = 254
const Data byte = 0
const Probe byte = 1
const Ack byte = 2

type Cipher struct {
	mu                       sync.Mutex
	local, remote            byte
	send, receive            cipher.AEAD
	counter, highest, window uint64
}

func NewKey() (*ecdh.PrivateKey, error) { return ecdh.X25519().GenerateKey(rand.Reader) }
func NewCipher(private *ecdh.PrivateKey, public []byte, room string, local, remote byte) (*Cipher, error) {
	if local < 1 || local > Participants || remote < 1 || remote > Participants || local == remote || len(room) < 16 || len(room) > 128 {
		return nil, errors.New("invalid peer identity")
	}
	key, e := ecdh.X25519().NewPublicKey(public)
	if e != nil {
		return nil, e
	}
	secret, e := private.ECDH(key)
	if e != nil {
		return nil, e
	}
	derive := func(from, to byte) (cipher.AEAD, error) {
		material, e := hkdf.Key(sha256.New, secret, []byte(room), fmt.Sprintf("ChillVPN/v1/AES256/%d/%d", from, to), 32)
		if e != nil {
			return nil, e
		}
		block, e := aes.NewCipher(material)
		if e != nil {
			return nil, e
		}
		return cipher.NewGCM(block)
	}
	tx, e := derive(local, remote)
	if e != nil {
		return nil, e
	}
	rx, e := derive(remote, local)
	if e != nil {
		return nil, e
	}
	return &Cipher{local: local, remote: remote, send: tx, receive: rx}, nil
}
func Header(frame []byte) (source, destination, kind byte, counter uint64, e error) {
	if len(frame) < HeaderSize+16 || len(frame) > MaxFrame || frame[0] != 'C' || frame[1] != 'V' || frame[2] != 1 || frame[3] < 1 || frame[3] > Participants || frame[4] < 1 || frame[4] > Participants || frame[3] == frame[4] || frame[5] > Ack {
		return 0, 0, 0, 0, errors.New("invalid packet header")
	}
	counter = binary.BigEndian.Uint64(frame[6:14])
	if counter == 0 {
		return 0, 0, 0, 0, errors.New("invalid packet counter")
	}
	return frame[3], frame[4], frame[5], counter, nil
}
func (c *Cipher) Seal(kind byte, payload []byte) ([]byte, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if kind > Ack || len(payload) > MTU || (kind != Data && len(payload) != 0) || c.counter == math.MaxUint64 {
		return nil, errors.New("invalid outgoing packet")
	}
	c.counter++
	header := []byte{'C', 'V', 1, c.local, c.remote, kind, 0, 0, 0, 0, 0, 0, 0, 0}
	binary.BigEndian.PutUint64(header[6:], c.counter)
	nonce := make([]byte, 12)
	copy(nonce[4:], header[6:])
	return c.send.Seal(header, nonce, payload, header), nil
}
func (c *Cipher) Open(frame []byte) (byte, []byte, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	src, dst, kind, count, e := Header(frame)
	if e != nil || src != c.remote || dst != c.local {
		return 0, nil, errors.New("incorrect packet peer")
	}
	if count <= c.highest {
		delta := c.highest - count
		if delta >= 64 || c.window&(uint64(1)<<delta) != 0 {
			return 0, nil, errors.New("replayed or old packet")
		}
	}
	nonce := make([]byte, 12)
	copy(nonce[4:], frame[6:14])
	plain, e := c.receive.Open(nil, nonce, frame[HeaderSize:], frame[:HeaderSize])
	if e != nil {
		return 0, nil, e
	}
	if kind != Data && len(plain) != 0 {
		return 0, nil, errors.New("invalid control packet")
	}
	// Only authenticated packets can advance the replay window.
	if count > c.highest {
		delta := count - c.highest
		if delta >= 64 {
			c.window = 1
		} else {
			c.window = (c.window << delta) | 1
		}
		c.highest = count
	} else {
		c.window |= uint64(1) << (c.highest - count)
	}
	return kind, plain, nil
}

// ParsePublic accepts only the unique padded encoding produced by NewKey.
// The same identity is used for membership, reconnects and packet state.
func ParsePublic(s string) ([32]byte, error) {
	var key [32]byte
	if len(s) == 44 {
		raw, err := base64.StdEncoding.Strict().DecodeString(s)
		if err == nil && len(raw) == len(key) && base64.StdEncoding.EncodeToString(raw) == s {
			copy(key[:], raw)
			if key != [32]byte{} {
				return key, nil
			}
		}
	}
	return [32]byte{}, errors.New("invalid peer public key")
}

// Zero only indicates that a LAN world has not been announced yet.
// It must never be passed to a firewall command as an allowed port.
func ValidGamePort(port uint16) bool {
	return port >= 1024 && port != 3389 && port != 5985 && port != 5986
}
func ValidRoomPort(port uint16, directOnly bool) bool {
	return (port == 0 && !directOnly) || ValidGamePort(port)
}

// Both adapters use 10.10.0.0/24 slot encoding inside authenticated packets.
func ValidateIP(packet []byte, source, destination byte, hostPort uint16) error {
	if source == destination || source < 1 || source > Participants || destination < 1 || destination > Participants || len(packet) < 20 || len(packet) > MTU || packet[0]>>4 != 4 {
		return errors.New("invalid IPv4 packet")
	}
	header := int(packet[0]&15) * 4
	if header < 20 || header > len(packet) || int(binary.BigEndian.Uint16(packet[2:4])) != len(packet) {
		return errors.New("invalid IPv4 length")
	}
	if binary.BigEndian.Uint16(packet[6:8])&0x3fff != 0 {
		return errors.New("fragmented packet not permitted")
	}
	if packet[12] != 10 || packet[13] != 10 || packet[14] != 0 || packet[15] != source || packet[16] != 10 || packet[17] != 10 || packet[18] != 0 || packet[19] != destination {
		return errors.New("packet escapes room or spoofs source")
	}
	if packet[9] == 1 {
		if len(packet) < header+8 {
			return errors.New("short ICMP")
		}
		if packet[header] != 0 && packet[header] != 8 {
			return errors.New("only ICMP echo permitted")
		}
		return nil
	}
	if packet[9] != 6 || len(packet) < header+20 {
		return errors.New("only Minecraft TCP and ICMP permitted")
	}
	// All Minecraft connections go to the host at slot 1. The reverse direction
	// must originate from that same port; other Windows services stay inaccessible.
	from := binary.BigEndian.Uint16(packet[header : header+2])
	to := binary.BigEndian.Uint16(packet[header+2 : header+4])
	if !ValidGamePort(from) || !ValidGamePort(to) || !ValidRoomPort(hostPort, false) {
		return errors.New("TCP service is outside room policy")
	}
	if source == 1 {
		flags := packet[header+13]
		if flags&0x02 != 0 && flags&0x10 == 0 {
			return errors.New("host-initiated TCP not permitted")
		}
		if hostPort == 0 || from == hostPort {
			return nil
		}
	}
	if destination == 1 && (hostPort == 0 || to == hostPort) {
		return nil
	}
	return errors.New("TCP port not in room policy")
}
