//go:build windows && amd64

package adapter

import (
	"bytes"
	"crypto/rand"
	"os"
	"path/filepath"
	"testing"

	"golang.org/x/sys/windows"
)

func TestWindowsAdapterIdentities(t *testing.T) {
	room, rid := identity(false)
	server, sid := identity(true)
	if room != "ChillAdapter" || server != "ChillServerAdapter" || rid == sid {
		t.Fatal("room and server identities must be independent")
	}
	for _, id := range []string{rid, sid} {
		if _, err := windows.GUIDFromString(id); err != nil {
			t.Fatal(err)
		}
	}
}

func TestConcurrentDriverPublication(t *testing.T) {
	// Exercise the shared-file race without loading a DLL or opening a device.
	path := filepath.Join(t.TempDir(), "driver.bin")
	start := make(chan struct{})
	results := make(chan error, 2)
	for range 2 {
		go func() {
			<-start
			results <- installDriver(path)
		}()
	}
	close(start)
	for range 2 {
		if err := <-results; err != nil {
			t.Error(err)
		}
	}
	data, err := os.ReadFile(path)
	if err != nil || !bytes.Equal(data, driver) {
		t.Fatal("incomplete driver after concurrent publication", err)
	}
}

func TestSeparateAdapterLeases(t *testing.T) {
	// Use a private test namespace. No actual adapter, Wintun or firewall call.
	suffix := ".test." + rand.Text()
	take := func(server bool, available bool) windows.Handle {
		t.Helper()
		name, id := identity(server)
		h, err := reserveAdapter(name, id+suffix)
		if (err == nil) != available {
			if h != 0 {
				windows.CloseHandle(h)
			}
			t.Fatalf("lease %s, expected available=%t, error=%v", name, available, err)
		}
		return h
	}
	room := take(false, true)
	defer windows.CloseHandle(room)
	guest := take(true, true)
	take(false, false)
	take(true, false)
	if err := windows.CloseHandle(guest); err != nil {
		t.Fatal(err)
	}
	take(false, false)
	defer windows.CloseHandle(take(true, true))
}
