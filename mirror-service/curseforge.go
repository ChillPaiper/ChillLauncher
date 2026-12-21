package main

import (
	"context"
	"crypto/sha1"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"strings"
	"time"
)

const cfPrefix = "/mirror/v1/curseforge/"
const cfFileLimit = 800 << 20

// The publisher's key stays on the VPS. Clients can request Minecraft
// metadata or an authorized file ID, never an arbitrary upstream URL.
type curseForge struct {
	keyFile       string
	client        *http.Client
	downloads     chan struct{}
	metadataSlots chan struct{}
}
type cfFile struct {
	ID        int64  `json:"id"`
	ModID     int64  `json:"modId"`
	GameID    int64  `json:"gameId"`
	Available bool   `json:"isAvailable"`
	Name      string `json:"fileName"`
	Size      int64  `json:"fileLength"`
	URL       string `json:"downloadUrl"`
	Hashes    []struct {
		Value string `json:"value"`
		Algo  int    `json:"algo"`
	} `json:"hashes"`
}
type cfMod struct {
	ID     int64 `json:"id"`
	GameID int64 `json:"gameId"`
	Allow  *bool `json:"allowModDistribution"`
}

func newCurseForge(keyFile string) *curseForge {
	client := &http.Client{Timeout: 5 * time.Minute, Transport: &http.Transport{
		Proxy: http.ProxyFromEnvironment, ResponseHeaderTimeout: 20 * time.Second,
		TLSHandshakeTimeout: 10 * time.Second, MaxIdleConnsPerHost: 8,
	}, CheckRedirect: func(req *http.Request, via []*http.Request) error {
		if len(via) >= 4 || !cfCDN(req.URL) {
			return fmt.Errorf("unapproved CurseForge redirect")
		}
		// Go may remove headers on cross-host redirects. Reapply only for
		// the exact official CDN hosts, never for a publisher-supplied host.
		req.Header.Set("x-api-key", via[0].Header.Get("x-api-key"))
		return nil
	}}
	return &curseForge{keyFile: keyFile, client: client, downloads: make(chan struct{}, 1), metadataSlots: make(chan struct{}, 8)}
}
func cfCDN(u *url.URL) bool {
	return u.Scheme == "https" && u.User == nil && (u.Port() == "" || u.Port() == "443") &&
		(u.Hostname() == "edge.forgecdn.net" || u.Hostname() == "mediafilez.forgecdn.net" || u.Hostname() == "media.forgecdn.net")
}
func (c *curseForge) key() string {
	bytes, err := os.ReadFile(c.keyFile)
	if err != nil || len(bytes) > 4096 {
		return ""
	}
	key := strings.TrimSpace(string(bytes))
	if strings.ContainsAny(key, "\r\n") {
		return ""
	}
	return key
}
func cfID(raw string) bool {
	n, e := strconv.ParseInt(raw, 10, 64)
	return e == nil && n > 0 && n < 1<<32
}
func cfAPIPath(r *http.Request) (string, bool) {
	path := strings.TrimPrefix(r.URL.Path, cfPrefix)
	parts := strings.Split(path, "/")
	if path == "mods/search" {
		q := url.Values{"gameId": {"432"}, "pageSize": {"24"}, "sortOrder": {"desc"}, "sortField": {"2"}}
		input := r.URL.Query()
		classes := map[string]bool{"5": true, "6": true, "12": true, "17": true, "4471": true, "6552": true}
		if !classes[input.Get("classId")] {
			return "", false
		}
		q.Set("classId", input.Get("classId"))
		if query := input.Get("searchFilter"); len(query) <= 160 {
			q.Set("searchFilter", query)
		} else {
			return "", false
		}
		if ver := input.Get("gameVersion"); len(ver) <= 64 {
			q.Set("gameVersion", ver)
		} else {
			return "", false
		}
		if loader := input.Get("modLoaderType"); loader != "" {
			if loader != "1" && loader != "4" && loader != "6" {
				return "", false
			}
			q.Set("modLoaderType", loader)
		}
		if index := input.Get("index"); index != "" {
			n, e := strconv.Atoi(index)
			if e != nil || n < 0 || n > 9976 {
				return "", false
			}
			q.Set("index", index)
		}
		return "/v1/mods/search?" + q.Encode(), true
	}
	if len(parts) < 2 || parts[0] != "mods" || !cfID(parts[1]) {
		return "", false
	}
	if len(parts) == 2 {
		return "/v1/mods/" + parts[1], true
	}
	if len(parts) == 4 && parts[2] == "files" && cfID(parts[3]) {
		return "/v1/" + path, true
	}
	if len(parts) == 3 && parts[2] == "files" {
		q := url.Values{"pageSize": {"50"}}
		for _, name := range []string{"gameVersion", "modLoaderType"} {
			value := r.URL.Query().Get(name)
			if len(value) > 64 {
				return "", false
			}
			if name == "modLoaderType" && value != "" && value != "1" && value != "4" && value != "6" {
				return "", false
			}
			if value != "" {
				q.Set(name, value)
			}
		}
		return "/v1/" + path + "?" + q.Encode(), true
	}
	return "", false
}
func (c *curseForge) json(ctx context.Context, path, key string) ([]byte, error) {
	select {
	case c.metadataSlots <- struct{}{}:
		defer func() { <-c.metadataSlots }()
	case <-ctx.Done():
		return nil, ctx.Err()
	}
	req, _ := http.NewRequestWithContext(ctx, "GET", "https://api.curseforge.com"+path, nil)
	req.Header.Set("x-api-key", key)
	req.Header.Set("Accept", "application/json")
	req.Header.Set("User-Agent", "ChillLauncher/1.7.2")
	resp, err := c.client.Do(req)
	if err != nil {
		return nil, fmt.Errorf("CurseForge unavailable")
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return nil, fmt.Errorf("CurseForge HTTP %d", resp.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, (4<<20)+1))
	if err != nil || len(body) > 4<<20 || !json.Valid(body) {
		return nil, fmt.Errorf("invalid CurseForge response")
	}
	return body, nil
}
func (c *curseForge) serve(w http.ResponseWriter, r *http.Request) {
	if r.Method != "GET" && r.Method != "HEAD" {
		http.Error(w, "method not allowed", 405)
		return
	}
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Cache-Control", "private, no-store")
	key := c.key()
	if r.URL.Path == cfPrefix+"status" {
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(map[string]bool{"available": key != ""})
		return
	}
	if key == "" {
		http.Error(w, "Каталог CurseForge временно недоступен", 503)
		return
	}
	if strings.HasPrefix(r.URL.Path, cfPrefix+"download/") {
		c.serveDownload(w, r, key)
		return
	}
	path, ok := cfAPIPath(r)
	if !ok {
		http.Error(w, "invalid request", 400)
		return
	}
	body, err := c.json(r.Context(), path, key)
	if err != nil {
		http.Error(w, "CurseForge временно недоступен", 502)
		return
	}
	// CDN query credentials must never be forwarded in metadata.
	var data any
	if json.Unmarshal(body, &data) != nil {
		http.Error(w, "invalid response", 502)
		return
	}
	cfSanitize(data)
	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(data)
}
func cfSanitize(value any) {
	switch v := value.(type) {
	case map[string]any:
		delete(v, "downloadUrl")
		for _, child := range v {
			cfSanitize(child)
		}
	case []any:
		for _, child := range v {
			cfSanitize(child)
		}
	}
}
func (c *curseForge) serveDownload(w http.ResponseWriter, r *http.Request, key string) {
	parts := strings.Split(strings.TrimPrefix(r.URL.Path, cfPrefix+"download/"), "/")
	if len(parts) != 2 || !cfID(parts[0]) || !cfID(parts[1]) {
		http.Error(w, "invalid file ID", 400)
		return
	}
	select {
	case c.downloads <- struct{}{}:
		defer func() { <-c.downloads }()
	case <-r.Context().Done():
		return
	}
	modBytes, err := c.json(r.Context(), "/v1/mods/"+parts[0], key)
	var mod struct {
		Data cfMod `json:"data"`
	}
	if err != nil || json.Unmarshal(modBytes, &mod) != nil || mod.Data.GameID != 432 || mod.Data.ID == 0 {
		http.Error(w, "project unavailable", 502)
		return
	}
	if mod.Data.Allow != nil && !*mod.Data.Allow {
		http.Error(w, "Автор разрешает загрузку только через CurseForge", 403)
		return
	}
	fileBytes, err := c.json(r.Context(), "/v1/mods/"+parts[0]+"/files/"+parts[1], key)
	var result struct {
		Data cfFile `json:"data"`
	}
	if err != nil || json.Unmarshal(fileBytes, &result) != nil {
		http.Error(w, "file unavailable", 502)
		return
	}
	file := result.Data
	if !file.Available || file.ModID != mod.Data.ID || file.GameID != 432 || strconv.FormatInt(file.ID, 10) != parts[1] || file.Size < 1 || file.Size > cfFileLimit {
		http.Error(w, "file unavailable", 403)
		return
	}
	var expected string
	for _, hash := range file.Hashes {
		if hash.Algo == 1 && len(hash.Value) == 40 {
			if b, e := hex.DecodeString(hash.Value); e == nil && len(b) == 20 {
				expected = strings.ToLower(hash.Value)
			}
		}
	}
	u, err := url.Parse(file.URL)
	if err != nil || !cfCDN(u) || expected == "" {
		http.Error(w, "Нет разрешённой ссылки на файл CurseForge", 403)
		return
	}
	req, _ := http.NewRequestWithContext(r.Context(), "GET", u.String(), nil)
	req.Header.Set("x-api-key", key)
	req.Header.Set("User-Agent", "ChillLauncher/1.7.2")
	resp, err := c.client.Do(req)
	if err != nil {
		http.Error(w, "download unavailable", 502)
		return
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		http.Error(w, "download unavailable", 502)
		return
	}
	// Spool before serving: only verified bytes reach a launcher, and each
	// completed request removes its temporary file. No permanent CF mirror.
	tmp, err := os.CreateTemp("", "chill-cf-*")
	if err != nil {
		http.Error(w, "download busy", 503)
		return
	}
	defer os.Remove(tmp.Name())
	defer tmp.Close()
	digest := sha1.New()
	size, err := io.Copy(io.MultiWriter(tmp, digest), io.LimitReader(resp.Body, file.Size+1))
	if err != nil || size != file.Size || hex.EncodeToString(digest.Sum(nil)) != expected {
		http.Error(w, "file verification failed", 502)
		return
	}
	w.Header().Set("Content-Type", "application/octet-stream")
	w.Header().Set("X-Content-SHA1", expected)
	w.Header().Set("Cache-Control", "private, no-store")
	http.ServeContent(w, r, file.Name, time.Time{}, tmp)
}
