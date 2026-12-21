package client

import (
	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/protocol"
	"encoding/base64"
	"encoding/json"
	"strings"
	"testing"
	"time"
)

func ticketKey(t *testing.T) string {
	key, err := protocol.NewKey()
	if err != nil {
		t.Fatal(err)
	}
	return base64.StdEncoding.EncodeToString(key.PublicKey().Bytes())
}

func TestTicketAdmission(t *testing.T) {
	host := ticketKey(t)
	guest := ticketKey(t)
	const profile = "{\"profile\":{\"schema\":1}}"
	e := &engine{
		cfg:           Config{Mode: "host", DirectOnly: true, Tickets: true, SignedProfile: profile},
		privatePublic: host,
		welcome:       broker.Welcome{Code: "ABCDEF", Room: strings.Repeat("a", 32), Port: 25565, Slot: 1},
		links:         map[byte]*link{},
		makeCipher:    func([]byte, byte) (*protocol.Cipher, error) { return nil, nil },
	}
	inv := e.issueTicket("op")
	if inv.Error != "" || inv.ID != "op" {
		t.Fatal("not issued")
	}
	now := time.Now()
	token, err := parseTicket(inv.Code, now)
	if err != nil {
		t.Fatal(err)
	}
	if token.Host != host || token.Profile != profile || token.Port != 25565 {
		t.Fatal("wrong owner")
	}
	for _, bad := range []string{"ABCDEF", "CST1-", "CST1-%", inv.Code + "=", inv.Code + "\n", strings.Repeat("a", 4097)} {
		if _, err := parseTicket(bad, now); err == nil {
			t.Fatal("accepted malformed ticket")
		}
	}
	if _, err := parseTicket(inv.Code, now.Add(10*time.Minute)); err == nil {
		t.Fatal("accepted expired ticket")
	}
	noDirect := Config{Mode: "guest", Ticket: inv.Code}
	if _, err := noDirect.prepareTicket(); err == nil {
		t.Fatal("ticket with relay enabled")
	}
	proof := token.proof(guest)
	p := &broker.Profile{Nickname: proof, Provider: "offline"}
	if err := broker.ValidateProfile(p); err != nil {
		t.Fatal(err)
	}
	hello, _ := json.Marshal(broker.Join{Type: "join", Public: guest, Profile: p, Code: token.Code})
	if strings.Contains(string(hello), base64.StdEncoding.EncodeToString(token.Key)) || strings.Contains(string(hello), "schema") {
		t.Fatal("broker learned secret")
	}
	h := broker.Member{Slot: 1, Connected: true, Public: host}
	g := broker.Member{Slot: 2, Connected: true, Public: guest, Profile: p, Endpoint: "203.0.113.22:45000"}
	for _, m := range []broker.Member{
		{Slot: 2, Connected: true, Public: guest},                    // old code alone
		{Slot: 2, Connected: true, Public: ticketKey(t), Profile: p}, // proof copied onto another key
		{Slot: 2, Connected: false, Public: guest, Profile: p},
	} {
		if err := e.members([]broker.Member{h, m}); err != nil || len(e.links) != 0 || len(e.membership) != 1 {
			t.Fatal("unapproved peer", err)
		}
	}
	changed := *token
	changed.Profile = "another server"
	if changed.proof(guest) == proof {
		t.Fatal("profile not bound")
	}
	e.reconnecting = true
	if err := e.members([]broker.Member{h, g}); err != nil || len(e.links) != 0 {
		t.Fatal("new admission while offline")
	}
	e.reconnecting = false
	if err := e.members([]broker.Member{h, g}); err != nil || len(e.links) != 1 || len(e.pendingTickets) != 0 {
		t.Fatal("valid guest not admitted", err)
	}
	link := e.links[2]
	if err := e.members([]broker.Member{h, g}); err != nil || e.links[2] != link {
		t.Fatal("membership refresh lost state")
	}
	replay := g
	replay.Slot = 3
	if err := e.members([]broker.Member{h, g, replay}); err != nil || len(e.links) != 1 {
		t.Fatal("replayed admission at another slot")
	}
	if err := e.members([]broker.Member{h}); err != nil || len(e.links) != 0 {
		t.Fatal("failed to evict stale link")
	}
	if err := e.members([]broker.Member{h, g}); err != nil || len(e.links) != 0 {
		t.Fatal("replayed ticket after leave")
	}
	another := e.issueTicket("another")
	old, err := parseTicket(another.Code, now)
	if err != nil {
		t.Fatal(err)
	}
	g.Profile = &broker.Profile{Nickname: old.proof(guest), Provider: "offline"}
	e.pendingTickets[0].Expires = time.Now().Unix() - 1
	if e.admitGuest(g) || len(e.pendingTickets) != 0 {
		t.Fatal("host accepted expired ticket")
	}
}

func TestTicketHostPin(t *testing.T) {
	owner := ticketKey(t)
	cfg := Config{Tickets: true, DirectOnly: true, Mode: "guest", Port: 25565, SignedProfile: "signed"}
	token := &roomTicket{Host: owner, Room: strings.Repeat("b", 32), Code: "ABCDEF"}
	member := broker.Member{Slot: 1, Connected: true, Public: owner}
	fresh := func() broker.Welcome {
		return broker.Welcome{Room: token.Room, Code: token.Code, Port: cfg.Port, Members: []broker.Member{member}}
	}
	w := fresh()
	if cfg.bindTicket(&w, token, true) != nil || w.SignedProfile != cfg.SignedProfile {
		t.Fatal("valid assignment rejected")
	}
	for _, alter := range []func(*broker.Welcome){
		func(x *broker.Welcome) { x.Port++ }, func(x *broker.Welcome) { x.Code = "BBCDEF" },
		func(x *broker.Welcome) { x.Members[0].Connected = false }, func(x *broker.Welcome) { x.Members[0].Public = ticketKey(t) },
		func(x *broker.Welcome) { x.SignedProfile = "broker choice" }, func(x *broker.Welcome) { x.Room = "other" },
	} {
		w := fresh()
		alter(&w)
		if cfg.bindTicket(&w, token, true) == nil {
			t.Fatal("host changed")
		}
	}
}
