package broker

import (
	"bytes"
	"encoding/base64"
	"image"
	"image/png"
	"strings"
	"testing"
)

func TestProfilesAcceptOnlyBoundedPublicData(t *testing.T) {
	var data bytes.Buffer
	_ = png.Encode(&data, image.NewNRGBA(image.Rect(0, 0, 8, 8)))
	valid := Profile{Nickname: "Player", Provider: "offline", Avatar: "data:image/png;base64," + base64.StdEncoding.EncodeToString(data.Bytes())}
	if err := ValidateProfile(&valid); err != nil {
		t.Fatal(err)
	}
	for _, p := range []Profile{
		{Nickname: "\nPlayer", Provider: "offline"},
		{Nickname: "Player", Provider: "secret-token"},
		{Nickname: "Player", Provider: "offline", Avatar: "https://private.example/skin"},
		{Nickname: "Player", Provider: "offline", Avatar: strings.Repeat("a", 2049)},
		{Nickname: "Player", Provider: "offline", Avatar: "data:image/png;base64,AAAA"},
	} {
		if ValidateProfile(&p) == nil {
			t.Fatal("invalid public profile accepted")
		}
	}
}
