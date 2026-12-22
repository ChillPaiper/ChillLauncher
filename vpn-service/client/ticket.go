package client

import (
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/protocol"
)

// In CST1 the broker sees an ordinary port-scoped room, never the ticket, its
// key or the signed Minecraft profile. It exchanges public UDP endpoints and
// membership only. Anyone with the inner v1 code can still see those endpoints.
const (
	ticketPrefix     = "CST1-"
	ticketLimit      = 4096
	ticketStatusCode = "TCKT23" // do not send the actual room code to the UI
)

type roomTicket struct {
	Code    string
	Room    string
	Host    string
	Port    uint16
	Expires int64
	Profile string
	Key     []byte
}

var errTicket = errors.New("Билет ChillServer неверен или истёк. Попроси владельца создать новый.")

func validPort(port uint16) bool { return port >= 1024 && port != 3389 && port != 5985 && port != 5986 }
func parseTicket(s string, now time.Time) (*roomTicket, error) {
	if len(s) > ticketLimit || !strings.HasPrefix(s, ticketPrefix) {
		return nil, errTicket
	}
	raw := s[len(ticketPrefix):]
	data, err := base64.RawURLEncoding.Strict().DecodeString(raw)
	if err != nil || base64.RawURLEncoding.EncodeToString(data) != raw {
		return nil, errTicket
	}
	var t roomTicket
	if json.Unmarshal(data, &t) != nil || !broker.CodePattern.MatchString(t.Code) || len(t.Key) != 32 ||
		!validPort(t.Port) || len(t.Profile) == 0 || len(t.Profile) > 2048 ||
		t.Expires <= now.Unix() || t.Expires > now.Add(broker.InviteTTL+time.Minute).Unix() {
		return nil, errTicket
	}
	if room, err := hex.DecodeString(t.Room); err != nil || len(room) != 16 {
		return nil, errTicket
	}
	if _, err := protocol.ParsePublic(t.Host); err != nil {
		return nil, errTicket
	}
	return &t, nil
}

// Bind the one-use capability to this guest's freshly generated key and all
// public ticket fields. Only this proof is sent in the v1 display name.
func (t roomTicket) proof(public string) string {
	mac := hmac.New(sha256.New, t.Key)
	t.Key = nil
	mac.Write([]byte("ChillServer/CST1/guest\x00"))
	data, _ := json.Marshal(t)
	mac.Write(data)
	mac.Write([]byte(public))
	return ticketPrefix + base64.RawURLEncoding.EncodeToString(mac.Sum(nil))
}
func (e *engine) issueTicket(id string) broker.Invitation {
	e.mu.Lock()
	defer e.mu.Unlock()
	result := broker.Invitation{Type: "invite", ID: id}
	if !e.cfg.DirectOnly || !e.cfg.Tickets || e.cfg.Mode != "host" || e.reconnecting {
		result.Error = "Координатор недоступен. Новые входы запрещены."
		return result
	}
	now := time.Now()
	e.pruneTickets(now.Unix())
	if len(e.pendingTickets) >= protocol.Participants-1 {
		result.Error = "Все билеты выданы. Дождись входа игрока или окончания срока действия."
		return result
	}
	t := roomTicket{Code: e.welcome.Code, Room: e.welcome.Room, Host: e.privatePublic,
		Port: e.welcome.Port, Expires: now.Add(broker.InviteTTL).Unix(), Profile: e.cfg.SignedProfile, Key: make([]byte, 32)}
	if _, err := rand.Read(t.Key); err != nil {
		result.Error = "Не удалось создать билет"
		return result
	}
	data, _ := json.Marshal(t)
	encoded := ticketPrefix + base64.RawURLEncoding.EncodeToString(data)
	if len(encoded) > ticketLimit {
		result.Error = "Слишком большой профиль сервера"
		return result
	}
	e.pendingTickets = append(e.pendingTickets, t)
	result.Code = encoded
	result.TTL = int(broker.InviteTTL.Seconds())
	return result
}

// Caller holds e.mu.
func (e *engine) pruneTickets(now int64) {
	kept := e.pendingTickets[:0]
	for _, t := range e.pendingTickets {
		if t.Expires > now {
			kept = append(kept, t)
		} else {
			clear(t.Key)
		}
	}
	clear(e.pendingTickets[len(kept):])
	e.pendingTickets = kept
}
func (e *engine) admitGuest(m broker.Member) bool {
	if m.Profile == nil || m.Profile.Provider != "offline" || !strings.HasPrefix(m.Profile.Nickname, ticketPrefix) {
		return false
	}
	if peer := e.links[m.Slot]; peer != nil && peer.public == m.Public {
		return peer.proof == m.Profile.Nickname
	}
	if !m.Connected || e.reconnecting || m.Public == e.privatePublic {
		return false
	}
	e.pruneTickets(time.Now().Unix())
	for i, t := range e.pendingTickets {
		if hmac.Equal([]byte(m.Profile.Nickname), []byte(t.proof(m.Public))) {
			clear(t.Key)
			last := len(e.pendingTickets) - 1
			e.pendingTickets[i] = e.pendingTickets[last]
			e.pendingTickets[last] = roomTicket{}
			e.pendingTickets = e.pendingTickets[:last]
			return true
		}
	}
	return false
}

func (cfg *Config) prepareTicket() (*roomTicket, error) {
	if cfg.Ticket == "" && !cfg.Tickets {
		return nil, nil
	}
	if !cfg.DirectOnly || cfg.Code != "" {
		return nil, errTicket
	}
	cfg.Tickets = true
	cfg.Profile = nil
	if cfg.Mode == "host" {
		if cfg.Ticket != "" || !validPort(cfg.Port) || len(cfg.SignedProfile) == 0 || len(cfg.SignedProfile) > 2048 {
			return nil, errTicket
		}
		return nil, nil
	}
	t, err := parseTicket(cfg.Ticket, time.Now())
	if err != nil {
		return nil, err
	}
	cfg.Ticket = ""
	cfg.Code = t.Code
	cfg.Port = t.Port
	cfg.SignedProfile = t.Profile
	return t, nil
}

// The signed metadata for a ticket comes from the owner's invitation, not
// from the public v1 service. Refuse changes before constructing the adapter.
func (cfg Config) bindTicket(w *broker.Welcome, t *roomTicket, first bool) error {
	if !cfg.Tickets {
		return nil
	}
	if w.Port != cfg.Port || w.SignedProfile != "" || w.DirectOnly {
		return errTicket
	}
	if t != nil {
		if w.Room != t.Room || w.Code != t.Code {
			return errTicket
		}
		hostOK := false
		for _, m := range w.Members {
			if m.Slot == 1 && m.Public == t.Host && (m.Connected || !first) {
				hostOK = true
			}
		}
		if !hostOK {
			return errTicket
		}
	}
	w.SignedProfile = cfg.SignedProfile
	return nil
}
