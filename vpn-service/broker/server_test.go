package broker

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"chilllauncher/vpn/protocol"
	"github.com/coder/websocket"
)

func connection(t *testing.T, url string, message Join) (*websocket.Conn, Welcome) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	conn, _, e := websocket.Dial(ctx, url, nil)
	if e != nil {
		t.Fatal(e)
	}
	t.Cleanup(func() { conn.CloseNow() })
	data, _ := json.Marshal(message)
	if e = conn.Write(ctx, websocket.MessageText, data); e != nil {
		t.Fatal(e)
	}
	_, data, e = conn.Read(ctx)
	if e != nil {
		t.Fatal(e)
	}
	var welcome Welcome
	if json.Unmarshal(data, &welcome) != nil || welcome.Type != "welcome" {
		t.Fatal(string(data))
	}
	return conn, welcome
}
func service(t *testing.T) (*Server, string) {
	s := New(3480)
	h := httptest.NewServer(s)
	t.Cleanup(h.Close)
	return s, "ws" + strings.TrimPrefix(h.URL, "http") + "/vpn/v1/rooms"
}
func pub(t *testing.T) string {
	key, e := protocol.NewKey()
	if e != nil {
		t.Fatal(e)
	}
	return base64.StdEncoding.EncodeToString(key.PublicKey().Bytes())
}
func TestRoomHasSixCharactersFourteenUniqueAddressesAndReleasesCode(t *testing.T) {
	s, url := service(t)
	s.CodeGenerator = func() (string, error) { return "ABCDEF", nil }
	host, w := connection(t, url, Join{Type: "create", Port: 25565, Public: pub(t)})
	if len(w.Code) != 6 || w.Slot != 1 {
		t.Fatal(w)
	}
	for slot := 2; slot <= 14; slot++ {
		_, guest := connection(t, url, Join{Type: "join", Code: w.Code, Public: pub(t)})
		if int(guest.Slot) != slot || guest.Room != w.Room {
			t.Fatal(guest)
		}
	}
	s.mu.Lock()
	if len(s.rooms[w.Code].members) != 14 {
		t.Fatal("incorrect participant limit")
	}
	s.mu.Unlock()
	leaveCtx, leaveCancel := context.WithTimeout(context.Background(), time.Second)
	if err := host.Write(leaveCtx, websocket.MessageText, []byte(`{"type":"leave"}`)); err != nil {
		t.Fatal(err)
	}
	leaveCancel()
	host.CloseNow()
	deadline := time.Now().Add(2 * time.Second)
	for {
		s.mu.Lock()
		empty := len(s.rooms) == 0 && len(s.tokens) == 0
		s.mu.Unlock()
		if empty {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("closed room retained its code or members")
		}
		time.Sleep(5 * time.Millisecond)
	}
	_, again := connection(t, url, Join{Type: "create", Port: 1212, Public: pub(t)})
	if again.Code != "ABCDEF" || again.Room == w.Room {
		t.Fatal("reused code retained encryption identity")
	}
}

func TestPortlessRoomSharesPublicProfilesAndActualWorld(t *testing.T) {
	_, url := service(t)
	hostProfile := &Profile{Nickname: "HostPlayer", Provider: "microsoft"}
	host, w := connection(t, url, Join{Type: "create", Public: pub(t), Profile: hostProfile})
	if w.Port != 0 || w.Members[0].Profile.Nickname != "HostPlayer" {
		t.Fatal("portless host profile missing")
	}
	guest, joined := connection(t, url, Join{Type: "join", Code: w.Code, Public: pub(t), Profile: &Profile{Nickname: "GuestPlayer", Provider: "elyby"}})
	if len(joined.Members) != 2 || joined.Members[1].Profile.Provider != "elyby" {
		t.Fatal("guest profile missing")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	if err := host.Write(ctx, websocket.MessageText, []byte(`{"type":"world","port":1488}`)); err != nil {
		t.Fatal(err)
	}
	for {
		_, data, err := guest.Read(ctx)
		if err != nil {
			t.Fatal(err)
		}
		var update Update
		_ = json.Unmarshal(data, &update)
		if update.WorldPort == 1488 {
			break
		}
	}
	// A guest cannot advertise a fake host-world address.
	if err := guest.Write(ctx, websocket.MessageText, []byte(`{"type":"world","port":1212}`)); err != nil {
		t.Fatal(err)
	}
	for {
		_, _, err := guest.Read(ctx)
		if err != nil {
			break
		}
	}
}
func TestCollisionRetriesWithoutReplacingRoom(t *testing.T) {
	s, url := service(t)
	n := 0
	s.CodeGenerator = func() (string, error) {
		n++
		if n < 3 {
			return "ABCDEF", nil
		}
		return "GHJKLM", nil
	}
	_, a := connection(t, url, Join{Type: "create", Port: 25565, Public: pub(t)})
	_, b := connection(t, url, Join{Type: "create", Port: 25565, Public: pub(t)})
	if a.Code == b.Code || n != 3 {
		t.Fatal(a.Code, b.Code, n)
	}
}
func TestLegacyBinaryNeverForwardedEvenWithoutUDPBinding(t *testing.T) {
	_, url := service(t)
	hostKey, _ := protocol.NewKey()
	guestKey, _ := protocol.NewKey()
	host, a := connection(t, url, Join{Type: "create", Port: 25565, Public: base64.StdEncoding.EncodeToString(hostKey.PublicKey().Bytes())})
	guest, b := connection(t, url, Join{Type: "join", Code: a.Code, Public: base64.StdEncoding.EncodeToString(guestKey.PublicKey().Bytes())})
	tx, _ := protocol.NewCipher(guestKey, hostKey.PublicKey().Bytes(), b.Room, b.Slot, a.Slot)

	ciphertext, _ := tx.Seal(protocol.Data, []byte("private Minecraft bytes"))
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	if e := guest.Write(ctx, websocket.MessageBinary, ciphertext); e != nil {
		t.Fatal(e)
	}
	// Confirm the broker processed the preceding frame before testing absence.
	if e := guest.Write(ctx, websocket.MessageText, []byte(`{"type":"leave"}`)); e != nil {
		t.Fatal(e)
	}
	for {
		kind, data, err := host.Read(ctx)
		if err != nil {
			t.Fatal(err)
		}
		if kind == websocket.MessageBinary {
			t.Fatal("broker forwarded a binary frame")
		}
		var update Update
		if json.Unmarshal(data, &update) == nil && len(update.Members) == 1 {
			break
		}
	}
}
func TestUDPRegistrationRejectsForgeryAndReplay(t *testing.T) {
	s, url := service(t)
	_, w := connection(t, url, Join{Type: "create", SplitUDP: true, Port: 25565, Public: pub(t)})
	key, _ := base64.StdEncoding.DecodeString(w.UDPKey)
	packet, _ := Binding(w.UDPID, key, 1)
	first := udpAddress("198.51.100.2", 12345)
	s.binding(packet, first)
	s.mu.Lock()
	actual := s.tokens[w.Token].endpoint
	s.mu.Unlock()
	if actual != first.String() {
		t.Fatal(actual)
	}
	s.binding(packet, udpAddress("198.51.100.3", 4444))
	forged, _ := Binding(w.UDPID, make([]byte, 32), 9999)
	s.binding(forged, udpAddress("198.51.100.4", 5555))
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.tokens[w.Token].endpoint != first.String() {
		t.Fatal("unauthenticated endpoint rebound")
	}
}
