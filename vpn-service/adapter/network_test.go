package adapter

import "testing"

func TestRoomAndServerSubnets(t *testing.T) {
	if network(false).Overlaps(network(true)) {
		t.Fatal("the room and server routes must coexist")
	}
	for _, tc := range []struct {
		server bool
		slot   byte
		want   string
	}{
		{false, 1, "10.10.0.1/28"},
		{false, 14, "10.10.0.14/28"},
		{true, 1, "10.100.10.1/24"},
		{true, 2, "10.100.10.2/24"},
		{true, 254, "10.100.10.254/24"},
	} {
		got := address(tc.slot, tc.server)
		if got.String() != tc.want || got.Masked() != network(tc.server) {
			t.Errorf("slot %d: address %v, want %s", tc.slot, got, tc.want)
		}
	}
}

func TestLauncherSlotLimits(t *testing.T) {
	for slot := -1; slot <= 256; slot++ {
		if validSlot(slot, false) != (slot >= 1 && slot <= 14) {
			t.Errorf("unexpected room slot policy at %d", slot)
		}
		if validSlot(slot, true) != (slot >= 2 && slot <= 254) {
			t.Errorf("unexpected server guest policy at %d", slot)
		}
	}
}
