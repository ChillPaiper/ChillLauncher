package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sync"
	"testing"
)

type roundTrip func(*http.Request) (*http.Response, error)

func (f roundTrip) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }
func TestRejectProxyAbuse(t *testing.T) {
	for _, s := range []string{"http://piston-data.mojang.com/a", "https://127.0.0.1/", "https://piston-data.mojang.com.evil.test/a", "https://u:p@piston-data.mojang.com/a", "https://piston-data.mojang.com:444/a", "https://piston-data.mojang.com/a#x", "https://piston-data.mojang.com/a/../b", "https://optifine.net/unknown"} {
		if _, e := sourceURL(s); e == nil {
			t.Fatal(s)
		}
	}
}
func TestInstallerCoordinateIsReadFromMaven(t *testing.T) {
	all := []string{"1.7.10-10.13.4.1614-1.7.10", "1.21.1-52.0.16"}
	if got := forgeCoordinate("1.7.10", "10.13.4.1614", all); got != all[0] {
		t.Fatal(got)
	}
	if forgeCoordinate("1.21.1", "52.0.15", all) != "" {
		t.Fatal("unpublished installer accepted")
	}
	if optifineForgeCoordinate("1.7.10", "#1614", all) != all[0] {
		t.Fatal("legacy Forge compatibility lost")
	}
	if optifineForgeCoordinate("1.7.10", "#1614", append(all, "1.7.10-10.14.0.1614-1.7.10")) != "" {
		t.Fatal("ambiguous compatibility guessed")
	}
}
func TestOptifineCompatibilityBelongsToItsOwnRow(t *testing.T) {
	html := `<h2>Minecraft 1.21.1</h2><tr><td><a href='adloadx?f=preview_OptiFine_1.21.1_HD_U_J2_pre1.jar'>Preview</a></td><td class='colForge'>N/A</td></tr><tr><td><a href='adloadx?f=OptiFine_1.21.1_HD_U_J1.jar'>Stable</a></td><td class='colForge'>52.0.16</td></tr><h2>Minecraft 1.20.1</h2><tr><td><a href='adloadx?f=OptiFine_1.20.1_HD_U_I6.jar'>other</a></td><td class='colForge'>47.2.18</td></tr>`
	v, ok := optifineFor(html, "1.21.1")
	if !ok || v.Forge != "52.0.16" || v.Filename != "OptiFine_1.21.1_HD_U_J1.jar" {
		t.Fatal(v)
	}
	if _, ok := optifineFor(html, "26.3"); ok {
		t.Fatal("invented compatibility")
	}
}
func TestCacheCoalescesAndKeepsExactBytes(t *testing.T) {
	c, e := newCache(t.TempDir(), 64<<20)
	if e != nil {
		t.Fatal(e)
	}
	t.Cleanup(func() { c.lock.Close() })
	payload := "verified library bytes"
	var mu sync.Mutex
	calls := 0
	c.client.Transport = roundTrip(func(r *http.Request) (*http.Response, error) {
		mu.Lock()
		calls++
		mu.Unlock()
		w := httptest.NewRecorder()
		w.WriteString(payload)
		response := w.Result()
		response.ContentLength = int64(len(payload))
		return response, nil
	})
	u, _ := sourceURL("https://libraries.minecraft.net/example.jar")
	var wg sync.WaitGroup
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			p, v, e := c.get(context.Background(), u)
			if e != nil {
				t.Error(e)
				return
			}
			b, e := os.ReadFile(p)
			if e != nil || string(b) != payload {
				t.Error("content changed")
			}
			hash := sha256.Sum256(b)
			if v.SHA256 != hex.EncodeToString(hash[:]) {
				t.Error("checksum changed")
			}
		}()
	}
	wg.Wait()
	if calls != 1 {
		t.Fatal(calls)
	}
}
func TestDistributionGatesDoNotFetchGameFiles(t *testing.T) {
	c, _ := newCache(t.TempDir(), 64<<20)
	t.Cleanup(func() { c.lock.Close() })
	c.game = false
	c.optifine = false
	c.client.Transport = roundTrip(func(r *http.Request) (*http.Response, error) {
		t.Error("restricted upstream contacted")
		return nil, io.EOF
	})
	for _, url := range []string{"https://piston-data.mojang.com/v1/objects/abc/client.jar", "https://resources.download.minecraft.net/ab/abcdef", "https://optifine.net/downloadx?f=OptiFine_1.21_HD_U_J1.jar&x=7b43480e6ccf26bad872c4c71322ac60"} {
		r := httptest.NewRequest("GET", "/mirror/v1/file?url="+httpQuery(url), nil)
		w := httptest.NewRecorder()
		c.serveFile(w, r)
		if w.Code != 451 {
			t.Fatal(w.Code)
		}
	}
}

func TestCacheRejectsSameSizeCorruptionAfterRestart(t *testing.T) {
	root := t.TempDir()
	c, _ := newCache(root, 64<<20)
	t.Cleanup(func() { c.lock.Close() })
	c.client.Transport = roundTrip(func(r *http.Request) (*http.Response, error) {
		w := httptest.NewRecorder()
		w.WriteString("correct")
		resp := w.Result()
		resp.ContentLength = 7
		return resp, nil
	})
	u, _ := sourceURL("https://libraries.minecraft.net/check.jar")
	path, _, e := c.get(context.Background(), u)
	if e != nil {
		t.Fatal(e)
	}
	if e = os.WriteFile(path, []byte("corrupt"), 0600); e != nil {
		t.Fatal(e)
	}
	c.lock.Close()
	restarted, e := newCache(root, 64<<20)
	if restarted != nil {
		t.Cleanup(func() { restarted.lock.Close() })
	}
	if e != nil || len(restarted.entries) != 0 {
		t.Fatal("corrupted cache retained", e)
	}
	restarted.client.Transport = c.client.Transport
	path, _, e = restarted.get(context.Background(), u)
	if e != nil {
		t.Fatal(e)
	}
	bytes, _ := os.ReadFile(path)
	if string(bytes) != "correct" {
		t.Fatal("bad cache not repaired")
	}
}

func TestCacheHasSingleProcessOwner(t *testing.T) {
	root := t.TempDir()
	c, e := newCache(root, 64<<20)
	if e != nil {
		t.Fatal(e)
	}
	t.Cleanup(func() { c.lock.Close() })
	second, e := newCache(root, 64<<20)
	if e == nil {
		second.lock.Close()
		t.Fatal("concurrent cache writers allowed")
	}
}

func TestDiskReserveEvictsIdleCacheEvenBelowCacheLimit(t *testing.T) {
	c, e := newCache(t.TempDir(), 64<<20)
	if e != nil {
		t.Fatal(e)
	}
	t.Cleanup(func() { c.lock.Close() })
	for _, key := range []string{"idle", "pinned", "active"} {
		if e := os.WriteFile(c.path(key), []byte("data"), 0600); e != nil {
			t.Fatal(e)
		}
		c.entries[key] = entry{Size: 4}
	}
	c.pinned["pinned"] = 1
	c.active["active"] = make(chan struct{})
	space := func(string) (int64, error) {
		if _, e := os.Stat(c.path("idle")); os.IsNotExist(e) {
			return (1 << 30) + 4, nil
		}
		return (1 << 30) - 1, nil
	}
	if e := c.evictWithSpace(1, space); e != nil {
		t.Fatal(e)
	}
	if _, e := os.Stat(c.path("idle")); !os.IsNotExist(e) {
		t.Fatal("idle cache did not release disk space")
	}
	for _, key := range []string{"pinned", "active"} {
		if _, e := os.Stat(c.path(key)); e != nil {
			t.Fatal("in-use cache was removed", key, e)
		}
	}
	if e := c.evictWithSpace(1, func(string) (int64, error) { return (1 << 30) - 1, nil }); e == nil {
		t.Fatal("disk reserve bypassed with only in-use entries")
	}
}

func TestPrewarmChecksWholeListBeforeFetching(t *testing.T) {
	c, e := newCache(t.TempDir(), 64<<20)
	if e != nil {
		t.Fatal(e)
	}
	t.Cleanup(func() { c.lock.Close() })
	c.game = false
	c.client.Transport = roundTrip(func(r *http.Request) (*http.Response, error) {
		t.Error("download before preflight")
		return nil, io.EOF
	})
	list := inventory{Format: 1, Files: []inventoryFile{{URL: "https://libraries.minecraft.net/a.jar", SHA1: "0000000000000000000000000000000000000000", Size: 10}, {URL: "https://piston-data.mojang.com/x/client.jar", SHA1: "0000000000000000000000000000000000000000", Size: 10}}}
	data, _ := json.Marshal(list)
	path := filepath.Join(t.TempDir(), "inventory.json")
	if e = os.WriteFile(path, data, 0600); e != nil {
		t.Fatal(e)
	}
	if e = c.prewarm(path); e == nil {
		t.Fatal("permission preflight bypassed")
	}
	c.game = true
	list.Files[0].Size = 128 << 20
	data, _ = json.Marshal(list)
	os.WriteFile(path, data, 0600)
	if e = c.prewarm(path); e == nil {
		t.Fatal("capacity preflight bypassed")
	}
}
