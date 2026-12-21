package broker

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"regexp"
	"strings"
	"time"
)

// Один действующий код на хост. Внутренний номер комнаты непригоден для гостевого входа.
const InviteTTL = 10 * time.Minute

var inviteID = regexp.MustCompile("^[0-9a-f-]{36}$")

var ServerCodePattern = regexp.MustCompile("^[0-9A-F]{20}$")

// Only the host supplies the registration secret, via stdin and then TLS.
// The coordinator never persists it or forwards it to participants. Sharing
// the invitation with a player doesn't grant the ability to host that code.
func ServerCode(secret string) (string, error) {
	raw, err := hex.DecodeString(secret)
	if err != nil || len(raw) != 32 || strings.ToLower(secret) != secret {
		return "", errors.New("invalid room secret")
	}
	digest := sha256.Sum256(raw)
	clear(raw)
	return strings.ToUpper(hex.EncodeToString(digest[:10])), nil
}

type Invitation struct {
	Type  string `json:"type"`
	ID    string `json:"id"`
	Code  string `json:"code,omitempty"`
	TTL   int    `json:"ttl,omitempty"`
	Error string `json:"error,omitempty"`
}

func validGamePort(port uint16) bool {
	return port >= 1024 && port != 3389 && port != 5985 && port != 5986
}

// Вызывается под s.mu. Число комнат ограничено, отдельная таблица живущих после выхода токенов не нужна.
func (s *Server) invitedRoom(code string) *room {
	if code == "" {
		return nil
	}
	for _, r := range s.rooms {
		if r.directOnly && r.inviteCode == code && (r.permanent || time.Now().Before(r.inviteExpires)) {
			return r
		}
	}
	return nil
}
func (s *Server) issue(p *peer, id string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	r := p.room
	if r == nil || !r.directOnly || !p.connected || p.slot != 1 || r.members[1] != p {
		return false
	}
	if r.permanent {
		return enqueue(p, Invitation{Type: "invite", ID: id, Code: r.inviteCode})
	}
	code, err := s.allocateCode()
	if err != nil {
		return enqueue(p, Invitation{Type: "invite", ID: id, Error: "Не удалось выдать код"})
	}
	r.inviteCode = code
	r.inviteExpires = time.Now().Add(InviteTTL)
	return enqueue(p, Invitation{Type: "invite", ID: id, Code: code, TTL: int(InviteTTL.Seconds())})
}
