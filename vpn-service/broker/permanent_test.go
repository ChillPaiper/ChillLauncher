package broker

import (
	"encoding/json"
	"strings"
	"testing"
	"time"

	"chilllauncher/vpn/protocol"
)

func newPeer() *peer {
	return &peer{queue: make(chan outgoing, 8), cancel: func() {}}
}
func TestServerRoomCapacityAndGuestIsolation(t *testing.T) {
	s := New(3480)
	host := newPeer()
	secret := strings.Repeat("00", 32)
	code, err := ServerCode(secret)
	if err != nil || code != "66687AADF862BD776C8F" {
		t.Fatal(code, err)
	}
	for _, bad := range []string{"", code, strings.Repeat("x", 64), strings.Repeat("A", 64)} {
		if _, err := ServerCode(bad); err == nil {
			t.Fatal("invalid secret accepted")
		}
	}
	create := Join{Type: "create", DirectOnly: true, Registration: secret, Port: 25565, SignedProfile: "fixture", Public: pub(t)}
	w, err := s.join(host, create)
	if err != nil || !w.Permanent || !w.DirectOnly || w.Code == code {
		t.Fatal("permanent room not created", err)
	}
	for range 2 {
		if !s.issue(host, "11111111-2222-4333-8444-555555555555") {
			t.Fatal("issue failed")
		}
		var invitation Invitation
		if json.Unmarshal((<-host.queue).data, &invitation) != nil || invitation.Code != code || invitation.TTL != 0 {
			t.Fatal("invite was not stable")
		}
	}
	if _, err = s.join(newPeer(), create); err == nil {
		t.Fatal("overwrote a connected host")
	}
	if _, err = s.join(newPeer(), Join{Type: "join", Public: pub(t), Code: code}); err == nil {
		t.Fatal("ordinary join accepted server code")
	}
	if _, err = s.join(newPeer(), Join{Type: "join", DirectOnly: true, Public: pub(t), Code: w.Code}); err == nil {
		t.Fatal("allowed internal room code as invite")
	}
	host.room.inviteExpires = time.Now().Add(-time.Hour)
	host.endpoint = "198.51.100.2:40000"
	for i := 2; i <= protocol.Participants; i++ {
		guest := newPeer()
		a, err := s.join(guest, Join{Type: "join", DirectOnly: true, Public: pub(t), Code: code, Profile: &Profile{Provider: "offline", Nickname: "Guest"}})
		if err != nil || int(a.Slot) != i || a.Room != w.Room || !a.Permanent || !a.DirectOnly {
			t.Fatalf("slot %d: %v", i, err)
		}
		if len(a.Members) != 2 || a.Members[1].Slot != a.Slot || a.Members[0].Endpoint != host.endpoint {
			t.Fatal("guest roster not restricted to host and self")
		}
		if data, err := json.Marshal(a); err != nil || strings.Contains(string(data), secret) || strings.Contains(string(data), code) {
			t.Fatal("leaked credential")
		}
		guest.endpoint = "198.51.100.25:50000"
	}
	if _, err = s.join(newPeer(), Join{Type: "join", DirectOnly: true, Public: pub(t), Code: code}); err == nil {
		t.Fatal("broadcast slot .255 assigned")
	}
	roster := membersFor(host.room, host)
	if len(roster) != 254 || roster[253].Slot != 254 {
		t.Fatal("incorrect capacity")
	}
	data, err := json.Marshal(Update{Type: "members", Members: roster})
	if err != nil || len(data) >= 64<<10 {
		t.Fatal("full roster exceeds client frame budget")
	}
	s.detach(host)
	if _, err = s.join(newPeer(), Join{Type: "join", DirectOnly: true, Public: pub(t), Code: code}); err == nil {
		t.Fatal("offline host admitted guest")
	}
	replacement := newPeer()
	if _, err = s.join(replacement, create); err != nil || replacement.room.inviteCode != code {
		t.Fatal("disconnected host lease not replaced", err)
	}
	s.remove(replacement)
	if s.invitedRoom(code) != nil || len(s.tokens) != 0 {
		t.Fatal("old registration retained")
	}
	create.Registration = strings.Repeat("ab", 32)
	if _, err = s.join(newPeer(), create); err != nil || s.invitedRoom(code) != nil {
		t.Fatal("old code survived rotation")
	}
}
