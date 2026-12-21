package broker

import (
	"context"
	"encoding/json"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func directSession(t *testing.T) (*Server, *peer, Welcome) {
	t.Helper()
	s := New(3480)
	host := &peer{queue: make(chan outgoing, 8), cancel: func() {}}
	w, err := s.join(host, Join{Type: "create", Port: 25565, Public: pub(t), DirectOnly: true})
	if err != nil || !w.DirectOnly {
		t.Fatal(err)
	}
	return s, host, w
}
func issueFor(t *testing.T, s *Server, host *peer) string {
	t.Helper()
	if !s.issue(host, "11111111-2222-4333-8444-555555555555") {
		t.Fatal("issue failed")
	}
	var reply Invitation
	if json.Unmarshal((<-host.queue).data, &reply) != nil || reply.TTL != 600 || !CodePattern.MatchString(reply.Code) {
		t.Fatal("bad invite")
	}
	return reply.Code
}
func TestDirectRoomNeverRelaysOrDowngrades(t *testing.T) {
	s, host, w := directSession(t)
	code := issueFor(t, s, host)
	for _, j := range []Join{{Type: "join", Code: w.Code, DirectOnly: true}, {Type: "join", Code: w.Code}, {Type: "join", Code: code}, {Type: "resume", Code: w.Code, Public: w.Members[0].Public, Token: w.Token}} {
		if j.Public == "" {
			j.Public = pub(t)
		}
		if _, err := s.join(&peer{}, j); err == nil {
			t.Fatal("mode downgrade")
		}
	}
	guest := &peer{queue: make(chan outgoing, 1), cancel: func() {}}
	join := Join{Type: "join", Code: code, Public: pub(t), DirectOnly: true}
	if _, err := s.join(guest, join); err != nil {
		t.Fatal(err)
	}
	if _, err := s.join(&peer{}, join); err == nil {
		t.Fatal("invite reuse")
	}

	if len(host.queue) != 0 {
		t.Fatal("nonzero relay")
	}
}
func TestInviteRotationTimeoutAndDisconnect(t *testing.T) {
	s, p, _ := directSession(t)
	old := issueFor(t, s, p)
	code := issueFor(t, s, p)
	if old == code || s.invitedRoom(old) != nil {
		t.Fatal("rotation")
	}
	p.room.inviteExpires = time.Now().Add(-1 * time.Second)
	if s.invitedRoom(code) != nil {
		t.Fatal("expired")
	}
	code = issueFor(t, s, p)
	s.detach(p)
	if _, err := s.join(&peer{}, Join{Type: "join", Code: code, Public: pub(t), DirectOnly: true}); err == nil {
		t.Fatal("offline host admitted guest")
	}
}
func TestDirectMemberEndpointsAndExplicitLeave(t *testing.T) {
	s, host, _ := directSession(t)
	a := &peer{queue: make(chan outgoing, 4), cancel: func() {}}
	_, err := s.join(a, Join{Type: "join", DirectOnly: true, Code: issueFor(t, s, host), Public: pub(t)})
	if err != nil {
		t.Fatal(err)
	}
	a.endpoint = "198.51.100.1:2000"
	host.endpoint = "198.51.100.2:3000"
	b := &peer{queue: make(chan outgoing, 4), cancel: func() {}}
	w, err := s.join(b, Join{Type: "join", DirectOnly: true, Code: issueFor(t, s, host), Public: pub(t)})
	if err != nil {
		t.Fatal(err)
	}
	if w.Members[0].Endpoint != host.endpoint || w.Members[1].Endpoint != "" {
		t.Fatal("guest address shared with a different guest")
	}
	s.remove(a)
	var update Update
	if json.Unmarshal((<-host.queue).data, &update) != nil || update.LeftSlot != a.slot {
		t.Fatal("explicit leave did not revoke the UDP slot")
	}
}
func TestIssueOverWebsocket(t *testing.T) {
	_, url := service(t)
	conn, w := connection(t, url, Join{Type: "create", Port: 25565, Public: pub(t), DirectOnly: true})
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	id := "11111111-2222-4333-8444-555555555555"
	data, _ := json.Marshal(Invitation{Type: "invite", ID: id})
	if err := conn.Write(ctx, websocket.MessageText, data); err != nil {
		t.Fatal(err)
	}
	for {
		_, data, err := conn.Read(ctx)
		if err != nil {
			t.Fatal(err)
		}
		var response Invitation
		if json.Unmarshal(data, &response) == nil && response.Type == "invite" {
			if response.ID != id || response.Code == w.Code {
				t.Fatal(response)
			}
			_, peer := connection(t, url, Join{Type: "join", Code: response.Code, Public: pub(t), DirectOnly: true})
			if !peer.DirectOnly || peer.Room != w.Room || peer.Port != 25565 {
				t.Fatal(peer)
			}
			break
		}
	}
}
