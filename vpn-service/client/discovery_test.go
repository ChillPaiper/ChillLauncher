package client

import "testing"

func TestLanAnnouncementUsesMinecraftPort(t *testing.T) {
	if lanPort("[MOTD]My world[/MOTD][AD]1488[/AD]") != 1488 {
		t.Fatal("world port not extracted")
	}
	for _, bad := range []string{"1488", "[AD]0[/AD]", "[AD]65536[/AD]", "[AD]bad[/AD]", "[AD]1488"} {
		if lanPort(bad) != 0 {
			t.Fatal("invalid announcement accepted")
		}
	}
}
