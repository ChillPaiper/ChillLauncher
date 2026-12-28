package main

import (
	"context"
	"crypto/sha1"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"
)

const cfPrefix = "/mirror/v1/curseforge/"
const cfFileLimit = 800 << 20

// The publisher's key stays on the VPS. Clients can request Minecraft
// metadata or an authorized file ID, never an arbitrary upstream URL.
type curseForge struct {
	keyFile       string
	api, cdn      *http.Client
	downloads     chan struct{}
	mu            sync.Mutex
	reserved      int64
	sources       map[netip.Addr]cfQuota
	nextSweep     time.Time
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

type cfQuota struct {
	until         time.Time
	count, active int
}

func cfSource(r *http.Request) netip.Addr {
	peer, err := netip.ParseAddrPort(r.RemoteAddr)
	if err != nil {
		return netip.Addr{}
	}
	ip := peer.Addr().Unmap()
	if ip.IsLoopback() {
		// Caddy adds the immediate client at the right of X-Forwarded-For.
		forwarded := r.Header.Values("X-Forwarded-For")
		if len(forwarded) > 0 {
			chain := strings.Split(forwarded[len(forwarded)-1], ",")
			if forwardedIP, err := netip.ParseAddr(strings.TrimSpace(chain[len(chain)-1])); err == nil && forwardedIP.Zone() == "" {
				ip = forwardedIP.Unmap()
			}
		}
	}
	if ip.Is6() {
		ip = netip.PrefixFrom(ip, 64).Masked().Addr()
	}
	return ip
}

func (c *curseForge) admit(ip netip.Addr) bool {
	now := time.Now()
	c.mu.Lock()
	defer c.mu.Unlock()
	if !now.Before(c.nextSweep) {
		for k, q := range c.sources {
			if q.active == 0 && !now.Before(q.until) {
				delete(c.sources, k)
			}
		}
		c.nextSweep = now.Add(time.Minute)
	}
	q, found := c.sources[ip]
	if !found && len(c.sources) >= 4096 {
		for k, item := range c.sources {
			if item.active == 0 && !now.Before(item.until) {
				delete(c.sources, k)
			}
		}
		if len(c.sources) >= 4096 {
			return false
		}
	}
	if !now.Before(q.until) {
		q.until = now.Add(time.Minute)
		q.count = 0
	}
	if q.count >= 600 || q.active >= 16 {
		return false
	}
	q.count++
	q.active++
	c.sources[ip] = q
	return true
}
func (c *curseForge) release(ip netip.Addr) {
	c.mu.Lock()
	defer c.mu.Unlock()
	q := c.sources[ip]
	q.active--
	c.sources[ip] = q
}

func (c *curseForge) reserve(path string, size int64) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	available, err := freeSpace(path)
	if err != nil || c.reserved+size > 2*cfFileLimit || available-c.reserved-size < 256<<20 {
		return false
	}
	c.reserved += size
	return true
}
func (c *curseForge) unreserve(size int64) {
	c.mu.Lock()
	c.reserved -= size
	c.mu.Unlock()
}

func newCurseForge(keyFile string) *curseForge {
	newTransport := func() *http.Transport {
		// Build a fresh transport per client instead of calling Clone(), which
		// can negotiate h2 over ALPN without HTTP/2 wiring against CloudFront.
		return &http.Transport{
			Proxy:                 http.ProxyFromEnvironment,
			ForceAttemptHTTP2:     true,
			ResponseHeaderTimeout: 20 * time.Second,
			TLSHandshakeTimeout:   10 * time.Second,
			MaxIdleConnsPerHost:   8,
			IdleConnTimeout:       time.Minute,
		}
	}
	// Publisher credentials are scoped to api.curseforge.com. Metadata
	// endpoints must never follow a redirect, including to a trusted CDN.
	api := &http.Client{Timeout: 35 * time.Second, Transport: newTransport(), CheckRedirect: func(*http.Request, []*http.Request) error {
		return http.ErrUseLastResponse
	}}
	cdn := &http.Client{Timeout: 5 * time.Minute, Transport: newTransport(), CheckRedirect: func(req *http.Request, via []*http.Request) error {
		if len(via) >= 4 || !cfCDN(req.URL) {
			return fmt.Errorf("unapproved CurseForge redirect")
		}
		req.Header.Del("x-api-key")
		return nil
	}}
	return &curseForge{keyFile: keyFile, api: api, cdn: cdn, sources: make(map[netip.Addr]cfQuota),
		downloads: make(chan struct{}, 2), metadataSlots: make(chan struct{}, 8)}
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
	req.Header.Set("User-Agent", "ChillLauncher/1.10.0")
	resp, err := c.api.Do(req)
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
	source := cfSource(r)
	if !c.admit(source) {
		http.Error(w, "busy", http.StatusTooManyRequests)
		return
	}
	defer c.release(source)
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
	modBytes, err := c.json(r.Context(), "/v1/mods/"+parts[0], key)
	var mod struct {
		Data cfMod `json:"data"`
	}
	if err != nil || json.Unmarshal(modBytes, &mod) != nil || mod.Data.GameID != 432 || strconv.FormatInt(mod.Data.ID, 10) != parts[0] {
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
	if r.Method == http.MethodHead {
		w.Header().Set("Content-Type", "application/octet-stream")
		w.Header().Set("Content-Length", strconv.FormatInt(file.Size, 10))
		w.Header().Set("X-Content-SHA1", expected)
		w.WriteHeader(http.StatusOK)
		return
	}
	select {
	case c.downloads <- struct{}{}:
	case <-r.Context().Done():
		return
	case <-time.After(20 * time.Second):
		http.Error(w, "download busy", 503)
		return
	}
	held := true
	defer func() {
		if held {
			<-c.downloads
		}
	}()
	dir, err := os.MkdirTemp("", "chill-cf-")
	if err != nil {
		http.Error(w, "download busy", 503)
		return
	}
	defer os.Remove(dir)
	if !c.reserve(dir, file.Size) {
		http.Error(w, "download busy", 503)
		return
	}
	defer c.unreserve(file.Size)
	req, err := http.NewRequestWithContext(r.Context(), "GET", u.String(), nil)
	if err != nil {
		http.Error(w, "invalid download URL", 502)
		return
	}
	req.Header.Set("User-Agent", "ChillLauncher/1.10.0")
	resp, err := c.cdn.Do(req)
	if err != nil {
		http.Error(w, "download unavailable", 502)
		return
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 || (resp.ContentLength >= 0 && resp.ContentLength != file.Size) {
		http.Error(w, "download unavailable", 502)
		return
	}
	// Spool before serving: only verified bytes reach a launcher, and each
	// completed request removes its temporary file. No permanent CF mirror.
	tmp, err := os.CreateTemp(dir, "part-*")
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
	// Slow downstream readers count against the disk budget, never against
	// the upstream download slots.
	<-c.downloads
	held = false
	http.ServeContent(w, r, file.Name, time.Time{}, tmp)
}
