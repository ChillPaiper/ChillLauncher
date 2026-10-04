package broker

import (
	"bytes"
	"encoding/base64"
	"errors"
	"image/png"
	"strings"
	"unicode"
)

// Profile contains public display data only; account credentials never enter rooms.
type Profile struct {
	Nickname string `json:"nickname"`
	Provider string `json:"provider"`
	Avatar   string `json:"avatar,omitempty"`
}

func ValidateProfile(p *Profile) error {
	if p == nil {
		return nil
	} // Older clients have no profile.
	if len(p.Nickname) < 1 || len(p.Nickname) > 64 || strings.TrimSpace(p.Nickname) != p.Nickname {
		return errors.New("invalid room nickname")
	}
	for _, r := range p.Nickname {
		if unicode.IsControl(r) {
			return errors.New("invalid room nickname")
		}
	}
	if p.Provider != "microsoft" && p.Provider != "elyby" && p.Provider != "offline" {
		return errors.New("invalid account provider")
	}
	if p.Avatar == "" {
		return nil
	}
	const prefix = "data:image/png;base64,"
	if len(p.Avatar) > 2048 || !strings.HasPrefix(p.Avatar, prefix) {
		return errors.New("invalid room avatar")
	}
	data, err := base64.StdEncoding.DecodeString(strings.TrimPrefix(p.Avatar, prefix))
	if err != nil {
		return errors.New("invalid room avatar")
	}
	image, err := png.DecodeConfig(bytes.NewReader(data))
	if err != nil || image.Width != 8 || image.Height != 8 {
		return errors.New("invalid room avatar size")
	}
	if _, err := png.Decode(bytes.NewReader(data)); err != nil {
		return errors.New("invalid room avatar")
	}
	return nil
}
