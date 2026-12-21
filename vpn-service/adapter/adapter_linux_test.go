//go:build linux && amd64

package adapter

import (
	"testing"

	"golang.org/x/sys/unix"
)

func TestLinuxDeviceNames(t *testing.T) {
	room, guest := deviceName(false), deviceName(true)
	if room != "ChillAdapter" || guest == room || guest == "chillserver0" || guest == "" {
		t.Fatalf("unexpected TUN names %q %q", room, guest)
	}
	for _, name := range []string{room, guest} {
		if _, err := unix.NewIfreq(name); err != nil {
			t.Fatal(err)
		}
	}
}
