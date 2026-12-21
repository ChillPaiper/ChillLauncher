package main

import (
	"net/http/httptest"
	"net/url"
	"testing"
)

func TestBukkitSearch(t *testing.T) {
	r := httptest.NewRequest("GET", cfPrefix+"mods/search?gameId=1&classId=5&gameVersion=1.21.11&index=20&searchFilter=worldedit", nil)
	p, ok := cfAPIPath(r)
	u, err := url.Parse(p)
	if !ok || err != nil || u.Path != "/v1/mods/search" || u.Query().Get("gameId") != "432" || u.Query().Get("classId") != "5" || u.Query().Get("index") != "20" || u.Query().Get("gameVersion") != "1.21.11" {
		t.Fatalf("Bukkit query: %q", p)
	}
	for _, bad := range []string{"classId=51", "classId=5&index=-1", "classId=5&modLoaderType=anything"} {
		if _, ok := cfAPIPath(httptest.NewRequest("GET", cfPrefix+"mods/search?"+bad, nil)); ok {
			t.Fatal(bad)
		}
	}
}
