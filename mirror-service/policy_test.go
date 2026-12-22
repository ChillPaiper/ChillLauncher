package main

import (
	"context"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestDistributionPolicyAllRoutes(t *testing.T) {
	c, err := newCache(t.TempDir(), 64<<20)
	if err != nil {
		t.Fatal(err)
	}
	defer c.lock.Close()
	c.game, c.optifine = false, false
	d := &driveStore{cache: c}
	for _, raw := range []string{
		"https://piston-data.mojang.com/package.JaR",
		"https://resources.download.minecraft.net/ab/abcdef",
		"https://optifine.net/downloadx?f=OptiFine_1.21_HD_U_J1.jar&x=0123456789abcdef0123456789abcdef",
	} {
		u, err := sourceURL(raw)
		if err != nil {
			t.Fatal(err)
		}
		if _, _, err = c.get(context.Background(), u); !errors.Is(err, upstreamStatus(451)) {
			t.Fatal(err)
		}
		if _, err = d.ensure(context.Background(), u, ""); !errors.Is(err, upstreamStatus(451)) {
			t.Fatal(err)
		}
		for _, handle := range []http.HandlerFunc{c.serveFile, d.serve, d.serveFast} {
			w := httptest.NewRecorder()
			handle(w, httptest.NewRequest("GET", "/?url="+url.QueryEscape(raw), nil))
			if w.Code != 451 {
				t.Fatalf("expected blocked response, got %d", w.Code)
			}
		}
	}
}

func TestOptifineCacheIdentity(t *testing.T) {
	const root = "https://optifine.net"
	const filename = "OptiFine_1.21.1_HD_U_J1.jar"
	for _, path := range []string{"/downloads?f=1", "/adloadx?f=" + filename + "&x=abc",
		"/adloadx?f=" + filename + "&f=" + filename, "/downloadx?f=" + filename + "&x=invalid"} {
		if _, err := sourceURL(root + path); err == nil {
			t.Errorf("accepted %q", path)
		}
	}
	a, err := sourceURL(root + "/downloadx?f=" + filename + "&x=0123456789abcdef0123456789abcdef")
	if err != nil {
		t.Fatal(err)
	}
	b, err := sourceURL(root + ":443/downloadx?x=abcdef0123456789abcdef0123456789&f=" + filename)
	if err != nil || driveKey(a) != driveKey(b) {
		t.Fatal("different cache keys for the same file")
	}
}

func TestCommunityDestinations(t *testing.T) {
	for _, addr := range []string{"0.1.1.1", "::ffff:127.0.0.1", "100.64.0.1", "198.18.0.1", "64:ff9b::1", "2002::1", "fe80::1", "2001:db8::1"} {
		if communityAddress(netip.MustParseAddr(addr)) {
			t.Errorf("accepted reserved address %s", addr)
		}
	}
	r := httptest.NewRequest("GET", "https://example.org:8443/", nil)
	if communityClient().CheckRedirect(r, nil) == nil {
		t.Error("wrong port accepted")
	}
}

func apiResponse(status int, content string) *http.Response {
	w := httptest.NewRecorder()
	w.WriteHeader(status)
	_, _ = io.WriteString(w, content)
	out := w.Result()
	out.ContentLength = int64(len(content))
	return out
}

func TestCurseForgeCredentialsAndHead(t *testing.T) {
	c := newCurseForge("")
	requests := 0
	c.api.Transport = roundTrip(func(r *http.Request) (*http.Response, error) {
		if r.URL.Host != "api.curseforge.com" || r.Header.Get("x-api-key") != "test-key" {
			t.Error("wrong API request")
		}
		if r.URL.Path == "/v1/mods/1" {
			return apiResponse(200, `{"data":{"id":1,"gameId":432}}`), nil
		}
		return apiResponse(200, `{"data":{"id":2,"gameId":432,"modId":1,"isAvailable":true,"fileName":"mock.jar","fileLength":3,"downloadUrl":"https://edge.forgecdn.net/a.jar","hashes":[{"algo":1,"value":"a9993e364706816aba3e25717850c26c9cd0d89d"}]}}`), nil
	})
	c.cdn.Transport = roundTrip(func(r *http.Request) (*http.Response, error) {
		if r.Header.Get("x-api-key") != "" {
			t.Error("unexpected credential on CDN request")
		}
		requests++
		if requests == 1 {
			res := apiResponse(302, "")
			res.Header.Set("Location", "https://media.forgecdn.net/a.jar")
			return res, nil
		}
		return apiResponse(200, "abc"), nil
	})
	if !errors.Is(c.api.CheckRedirect(nil, nil), http.ErrUseLastResponse) {
		t.Fatal("metadata redirects enabled")
	}
	for _, method := range []string{"HEAD", "GET"} {
		w := httptest.NewRecorder()
		c.serveDownload(w, httptest.NewRequest(method, cfPrefix+"download/1/2", nil), "test-key")
		if w.Code != 200 || w.Header().Get("Content-Length") != "3" {
			t.Fatal(w.Code, w.Body.String())
		}
		if method == "HEAD" && (requests != 0 || w.Body.Len() != 0) {
			t.Fatal("HEAD downloaded the file")
		}
		if method == "GET" && (requests != 2 || w.Body.String() != "abc") {
			t.Fatal("unexpected file")
		}
		if len(c.downloads) != 0 || c.reserved != 0 {
			t.Fatal("leaked download resources")
		}
	}
}

func TestVersionedCacheRefresh(t *testing.T) {
	c, err := newCache(t.TempDir(), 64<<20)
	if err != nil {
		t.Fatal(err)
	}
	defer c.lock.Close()
	u, _ := sourceURL("https://meta.fabricmc.net/v2/versions.json")
	body := "first"
	c.client.Transport = roundTrip(func(*http.Request) (*http.Response, error) { return apiResponse(200, body), nil })
	first, old, err := c.get(context.Background(), u)
	if err != nil {
		t.Fatal(err)
	}
	old.Updated = time.Now().Add(-time.Hour)
	c.entries[driveKey(u)] = old
	body = "second"
	second, _, err := c.get(context.Background(), u)
	if err != nil {
		t.Fatal(err)
	}
	if first == second || !strings.HasSuffix(second, ".bin") || c.reserved != 0 {
		t.Fatal("invalid generation")
	}
	if _, err := os.Stat(first); !os.IsNotExist(err) {
		t.Error("old generation retained")
	}
	if _, err := os.Stat(filepath.Join(c.root, driveKey(u)+".json")); err != nil {
		t.Error(err)
	}
	if got, err := os.ReadFile(second); err != nil || string(got) != body {
		t.Error("wrong generation contents")
	}
}
