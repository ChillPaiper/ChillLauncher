// Package main serves official launcher resources through a bounded disk cache.
// It is deliberately not a general HTTP proxy: upstream URLs are allowlisted.
package main

import (
	"context"
	"crypto/sha1"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"sync"
	"time"
)

const maxFile = int64(512 << 20)
const maxMetadata = int64(32 << 20)

type upstreamStatus int

func (s upstreamStatus) Error() string { return fmt.Sprintf("upstream HTTP %d", s) }

var hosts = map[string]bool{
	"launchermeta.mojang.com": true, "piston-meta.mojang.com": true,
	"piston-data.mojang.com": true, "launcher.mojang.com": true,
	"libraries.minecraft.net": true, "resources.download.minecraft.net": true,
	"meta.fabricmc.net": true, "maven.fabricmc.net": true,
	"files.minecraftforge.net": true, "maven.minecraftforge.net": true,
	"maven.neoforged.net": true, "optifine.net": true,
}

var optifineFile = regexp.MustCompile(`^(preview_)?OptiFine_[A-Za-z0-9_][A-Za-z0-9_.]{0,150}\.jar$`)
var generatedObject = regexp.MustCompile(`^[0-9a-f]{64}-[0-9a-f]{64}\.bin$`)

func sourceURL(raw string) (*url.URL, error) {
	if len(raw) > 4096 {
		return nil, errors.New("URL too long")
	}
	u, e := url.Parse(raw)
	if e != nil || u.Scheme != "https" || u.User != nil || u.Fragment != "" || (u.Port() != "" && u.Port() != "443") || !hosts[u.Hostname()] {
		return nil, errors.New("unapproved upstream")
	}
	if strings.Contains(u.Path, "..") || strings.ContainsAny(u.Path, "\\\x00\r\n") {
		return nil, errors.New("invalid upstream path")
	}
	if u.Hostname() == "optifine.net" {
		query, err := url.ParseQuery(u.RawQuery)
		if err != nil || u.ForceQuery {
			return nil, errors.New("invalid OptiFine query")
		}
		switch u.Path {
		case "/downloads":
			if u.RawQuery != "" {
				return nil, errors.New("no query permitted")
			}
		case "/adloadx", "/downloadx":
			file := query.Get("f")
			if len(query["f"]) != 1 || !optifineFile.MatchString(file) || strings.Contains(file, "..") {
				return nil, errors.New("invalid OptiFine filename")
			}
			if u.Path == "/adloadx" {
				if len(query) != 1 {
					return nil, errors.New("unexpected OptiFine fields")
				}
			} else {
				token, err := hex.DecodeString(query.Get("x"))
				if err != nil || len(token) != 16 || len(query["x"]) != 1 || len(query) != 2 {
					return nil, errors.New("invalid OptiFine download token")
				}
			}
		default:
			return nil, errors.New("unapproved OptiFine endpoint")
		}
		u.RawQuery = query.Encode()
	} else if u.RawQuery != "" {
		return nil, errors.New("upstream query not permitted")
	}
	u.RawPath = ""
	u.Host = u.Hostname()
	u.ForceQuery = false
	return u, nil
}

type entry struct {
	Versioned bool      `json:"versioned,omitempty"`
	Size      int64     `json:"size"`
	Type      string    `json:"type"`
	Updated   time.Time `json:"updated"`
	SHA256    string    `json:"sha256"`
	SHA1      string    `json:"sha1,omitempty"`
}
type cache struct {
	root           string
	limit          int64
	client         *http.Client
	slots          chan struct{}
	mu             sync.Mutex
	entries        map[string]entry
	active         map[string]chan struct{}
	pinned         map[string]int
	reserved       int64
	game, optifine bool
	catalogs       map[string]available
	catalogActive  map[string]chan struct{}
	catalogSlots   chan struct{}
	lock           *os.File
	community      *http.Client
	drive          *driveStore
}

func newCache(root string, limit int64) (*cache, error) {
	if limit < 64<<20 {
		return nil, errors.New("cache limit must be at least 64 MiB")
	}
	if e := os.MkdirAll(root, 0700); e != nil {
		return nil, e
	}
	info, e := os.Lstat(root)
	if e != nil || !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
		return nil, errors.New("cache must be an ordinary directory")
	}
	lock, e := lockCache(root)
	if e != nil {
		return nil, fmt.Errorf("cache already used by another process: %w", e)
	}
	c := &cache{root: root, limit: limit, slots: make(chan struct{}, 4), entries: map[string]entry{}, active: map[string]chan struct{}{},
		lock:     lock,
		catalogs: map[string]available{}, catalogActive: map[string]chan struct{}{}, catalogSlots: make(chan struct{}, 2),
		pinned: map[string]int{}, game: os.Getenv("ALLOW_GAME_DISTRIBUTION") == "true", optifine: os.Getenv("ALLOW_OPTIFINE_DISTRIBUTION") == "true"}
	c.client = &http.Client{Timeout: 5 * time.Minute, Transport: &http.Transport{Proxy: http.ProxyFromEnvironment, MaxIdleConns: 16, MaxIdleConnsPerHost: 4, IdleConnTimeout: time.Minute, DialContext: (&net.Dialer{Timeout: 15 * time.Second}).DialContext},
		CheckRedirect: func(r *http.Request, via []*http.Request) error {
			if len(via) >= 4 {
				return errors.New("too many redirects")
			}
			target, e := sourceURL(r.URL.String())
			if e != nil {
				return e
			}
			if !c.permitted(target) {
				return upstreamStatus(451)
			}
			r.URL = target
			return nil
		}}
	c.community = communityClient()
	files, err := os.ReadDir(root)
	if err != nil {
		lock.Close()
		return nil, err
	}
	live := make(map[string]bool)
	for _, f := range files {
		if f.IsDir() || !strings.HasSuffix(f.Name(), ".json") {
			continue
		}
		key := strings.TrimSuffix(f.Name(), ".json")
		if len(key) != 64 {
			continue
		}
		if _, e := hex.DecodeString(key); e != nil {
			continue
		}
		var v entry
		file, e := os.Open(filepath.Join(root, f.Name()))
		if e != nil {
			continue
		}
		data, e := io.ReadAll(io.LimitReader(file, 8193))
		file.Close()
		if e != nil || len(data) > 8192 || json.Unmarshal(data, &v) != nil {
			continue
		}
		if digest, err := hex.DecodeString(v.SHA256); err != nil || len(digest) != sha256.Size {
			continue
		}
		object := c.object(key, v)
		info, e := os.Lstat(object)
		if e == nil && info.Mode().IsRegular() && info.Size() == v.Size && v.Size > 0 && v.Size <= maxFile {
			file, e := os.Open(object)
			if e != nil {
				continue
			}
			hash := sha256.New()
			_, e = io.Copy(hash, file)
			file.Close()
			if e == nil && hex.EncodeToString(hash.Sum(nil)) == v.SHA256 {
				live[filepath.Base(object)] = true
				c.entries[key] = v
			} else {
				_ = os.Remove(object)
				_ = os.Remove(filepath.Join(root, f.Name()))
			}
		}
	}
	// A crash before publishing a new metadata pointer can only leave an
	// unreferenced generation. The process owns the cache lock here.
	for _, f := range files {
		if f.Type().IsRegular() && generatedObject.MatchString(f.Name()) && !live[f.Name()] {
			_ = os.Remove(filepath.Join(root, f.Name()))
		}
	}
	return c, nil
}
func (c *cache) object(key string, v entry) string {
	if v.Versioned {
		return c.path(key + "-" + v.SHA256)
	}
	return c.path(key)
}
func (c *cache) path(key string) string { return filepath.Join(c.root, key+".bin") }
func isMetadata(u *url.URL) bool {
	return strings.HasSuffix(u.Path, ".json") || strings.Contains(u.Hostname(), "meta.") || u.Path == "/downloads" || u.Path == "/adloadx" || strings.Contains(u.Path, "/api/") || strings.HasSuffix(u.Path, ".xml")
}
func (c *cache) permitted(u *url.URL) bool {
	if u.Hostname() == "optifine.net" && u.Path == "/downloadx" {
		return c.optifine
	}
	if u.Hostname() == "resources.download.minecraft.net" {
		return c.game
	}
	if (u.Hostname() == "piston-data.mojang.com" || u.Hostname() == "launcher.mojang.com") && strings.HasSuffix(strings.ToLower(u.Path), ".jar") {
		return c.game
	}
	return true
}
func (c *cache) evict(required int64) error {
	return c.evictWithSpace(required, freeSpace)
}

// The filesystem is shared with site releases and the prewarm cache. A cache
// below its own byte limit may still need eviction to maintain the disk reserve.
func (c *cache) evictWithSpace(required int64, available func(string) (int64, error)) error {
	free, e := available(c.root)
	if e != nil {
		return e
	}
	var total int64
	type candidate struct {
		key string
		v   entry
	}
	list := []candidate{}
	for k, v := range c.entries {
		total += v.Size
		if c.active[k] == nil && c.pinned[k] == 0 {
			list = append(list, candidate{k, v})
		}
	}
	sort.Slice(list, func(i, j int) bool { return list[i].v.Updated.Before(list[j].v.Updated) })
	for _, x := range list {
		if total+c.reserved+required <= c.limit && free-required-c.reserved >= 1<<30 {
			break
		}
		if e := os.Remove(c.object(x.key, x.v)); e != nil && !errors.Is(e, os.ErrNotExist) {
			return e
		}
		_ = os.Remove(filepath.Join(c.root, x.key+".json"))
		delete(c.entries, x.key)
		total -= x.v.Size
		free, e = available(c.root)
		if e != nil {
			return e
		}
	}
	if total+c.reserved+required > c.limit {
		return errors.New("cache capacity reached")
	}
	if free-required-c.reserved < 1<<30 {
		return errors.New("less than 1 GiB reserve disk space")
	}
	return nil
}
func (c *cache) get(ctx context.Context, u *url.URL) (string, entry, error) {
	if !c.permitted(u) {
		return "", entry{}, upstreamStatus(451)
	}
	key := driveKey(u)
	for {
		c.mu.Lock()
		old, exists := c.entries[key]
		if exists && (!isMetadata(u) || time.Since(old.Updated) < 15*time.Minute) {
			c.mu.Unlock()
			return c.object(key, old), old, nil
		}
		if done := c.active[key]; done != nil {
			c.mu.Unlock()
			select {
			case <-done:
				continue
			case <-ctx.Done():
				return "", entry{}, ctx.Err()
			}
		}
		done := make(chan struct{})
		c.active[key] = done
		c.mu.Unlock()
		defer func() { c.mu.Lock(); delete(c.active, key); close(done); c.mu.Unlock() }()
		select {
		case c.slots <- struct{}{}:
		case <-ctx.Done():
			return "", entry{}, ctx.Err()
		}
		defer func() { <-c.slots }()
		file, v, e := c.fetch(ctx, u, key)
		if e != nil && exists {
			return c.object(key, old), old, nil
		}
		return file, v, e
	}
}
func (c *cache) fetchFrom(ctx context.Context, cancel context.CancelFunc, source, target *url.URL, key, expectedSHA1 string, client *http.Client) (string, entry, error) {
	u := source
	request, e := http.NewRequestWithContext(ctx, http.MethodGet, target.String(), nil)
	if e != nil {
		return "", entry{}, e
	}
	request.Header.Set("User-Agent", "ChillLauncher-mirror/1.7.2")
	response, e := client.Do(request)
	if e != nil {
		return "", entry{}, e
	}
	defer response.Body.Close()
	if response.StatusCode != 200 {
		return "", entry{}, upstreamStatus(response.StatusCode)
	}
	limit := maxFile
	if isMetadata(u) {
		limit = maxMetadata
	}
	if response.ContentLength > limit {
		return "", entry{}, errors.New("upstream file too large")
	}
	required := response.ContentLength
	if required < 0 {
		required = limit
	}
	c.mu.Lock()
	e = c.evict(required)
	if e == nil {
		c.reserved += required
	}
	c.mu.Unlock()
	if e != nil {
		return "", entry{}, e
	}
	reserved := true
	defer func() {
		if reserved {
			c.mu.Lock()
			c.reserved -= required
			c.mu.Unlock()
		}
	}()
	temp, e := os.CreateTemp(c.root, ".incoming-")
	if e != nil {
		return "", entry{}, e
	}
	defer os.Remove(temp.Name())
	hash := sha256.New()
	legacyHash := sha1.New()
	size, e := io.Copy(io.MultiWriter(temp, hash, legacyHash), io.LimitReader(response.Body, limit+1))
	if e == nil && (size == 0 || size > limit || (response.ContentLength >= 0 && size != response.ContentLength)) {
		e = errors.New("incomplete or oversized upstream file")
	}
	if e == nil && expectedSHA1 != "" && hex.EncodeToString(legacyHash.Sum(nil)) != expectedSHA1 {
		e = errors.New("download source SHA1 mismatch")
	}
	if e == nil {
		e = temp.Sync()
	}
	closeErr := temp.Close()
	if e == nil {
		e = closeErr
	}
	if e != nil {
		return "", entry{}, e
	}
	v := entry{Size: size, Type: response.Header.Get("Content-Type"), Updated: time.Now().UTC(), SHA256: hex.EncodeToString(hash.Sum(nil)), SHA1: hex.EncodeToString(legacyHash.Sum(nil))}
	if target.Hostname() == "127.0.0.1" && c.drive != nil {
		if expected, exists := c.drive.record(driveKey(source)); !exists || expected.SHA256 != v.SHA256 || expected.Size != v.Size {
			return "", entry{}, errors.New("Drive cache SHA256 mismatch")
		}
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if e = ctx.Err(); e != nil {
		return "", entry{}, e
	}
	c.reserved -= required
	reserved = false
	if e = c.evict(size); e != nil {
		return "", entry{}, e
	}
	v.Versioned = true
	data, _ := json.Marshal(v)
	metadataTemp, e := os.CreateTemp(c.root, ".metadata-")
	if e != nil {
		return "", entry{}, e
	}
	defer os.Remove(metadataTemp.Name())
	if _, e = metadataTemp.Write(data); e == nil {
		e = metadataTemp.Sync()
	}
	if ce := metadataTemp.Close(); e == nil {
		e = ce
	}
	if e != nil {
		return "", entry{}, e
	}
	// Publish immutable bytes first. A single atomic manifest replacement
	// commits the generation, so fallback never mixes old and new content.
	old, exists := c.entries[key]
	previous, next := c.object(key, old), c.object(key, v)
	if !exists || previous != next {
		if e = os.Rename(temp.Name(), next); e != nil {
			return "", entry{}, e
		}
	}
	if e = os.Rename(metadataTemp.Name(), filepath.Join(c.root, key+".json")); e != nil {
		if !exists || previous != next {
			_ = os.Remove(next)
		}
		return "", entry{}, e
	}
	c.entries[key] = v
	cancel() // Other sources check ctx under the same lock before committing.
	if exists && previous != next {
		_ = os.Remove(previous)
	}
	return next, v, nil
}
func (c *cache) serveFile(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		http.Error(w, "method not allowed", 405)
		return
	}
	u, e := sourceURL(r.URL.Query().Get("url"))
	if e != nil {
		http.Error(w, "unapproved upstream", 400)
		return
	}
	if !c.permitted(u) {
		http.Error(w, "distribution permission required", http.StatusUnavailableForLegalReasons)
		return
	}
	path, v, e := c.get(r.Context(), u)
	if e != nil {
		log.Printf("fetch %s: %v", u.Hostname(), e)
		http.Error(w, "upstream temporarily unavailable", 502)
		return
	}
	f, e := os.Open(path)
	if e != nil {
		http.Error(w, "cache unavailable", 503)
		return
	}
	defer f.Close()
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Content-Security-Policy", "sandbox; default-src 'none'")
	w.Header().Set("Content-Type", v.Type)
	w.Header().Set("X-Content-SHA256", v.SHA256)
	w.Header().Set("ETag", `"`+v.SHA256+`"`)
	if isMetadata(u) {
		w.Header().Set("Cache-Control", "public, max-age=300")
	} else {
		w.Header().Set("Cache-Control", "public, max-age=86400")
	}
	http.ServeContent(w, r, filepath.Base(u.Path), v.Updated, f)
}
func (c *cache) json(ctx context.Context, raw string, target any) error {
	u, e := sourceURL(raw)
	if e != nil {
		return e
	}
	path, _, e := c.get(ctx, u)
	if e != nil {
		return e
	}
	f, e := os.Open(path)
	if e != nil {
		return e
	}
	defer f.Close()
	return json.NewDecoder(io.LimitReader(f, maxMetadata)).Decode(target)
}
func main() {
	listen := flag.String("listen", "127.0.0.1:9088", "HTTP listen address behind Caddy")
	root := flag.String("cache", "cache", "ordinary cache directory")
	limit := flag.Int64("cache-bytes", 1<<30, "maximum disk cache bytes")
	prewarm := flag.String("prewarm", "", "explicit administrative prewarm inventory (then exit)")
	driveConfig := flag.String("drive-config", "", "private rclone config for the supplied ChillLauncher folder")
	rclone := flag.String("rclone", "/opt/chilllauncher-drive/rclone", "rclone executable")
	driveInventory := flag.String("drive-prewarm", "", "upload verified inventory to Drive, then exit")
	driveIndex := flag.String("drive-index", "", "shared Drive records directory (no credentials)")
	cfKeyFile := flag.String("curseforge-key-file", "/var/lib/chilllauncher-drive/curseforge.key", "private CurseForge publisher key file")
	flag.Parse()
	c, e := newCache(*root, *limit)
	if e != nil {
		log.Fatal(e)
	}
	defer c.lock.Close()
	if *prewarm != "" {
		if e = c.prewarm(*prewarm); e != nil {
			log.Fatal(e)
		}
		return
	}
	mux := http.NewServeMux()
	mux.HandleFunc(cfPrefix, newCurseForge(*cfKeyFile).serve)
	mux.HandleFunc("/mirror/v1/file", c.serveFile)
	if *driveConfig != "" {
		drive, e := newDriveStore(c, *driveConfig, *rclone, *driveIndex)
		if e != nil {
			log.Fatal(e)
		}
		c.drive = drive
		if *driveInventory != "" {
			if e = drive.prewarm(*driveInventory); e != nil {
				log.Fatal(e)
			}
			return
		}
		mux.HandleFunc("/mirror/v1/drive", drive.serve)
		mux.HandleFunc("/mirror/v1/fast", drive.serveFast)
	}
	mux.HandleFunc("/mirror/v1/loaders", c.serveLoaders)
	mux.HandleFunc("/mirror/v1/health", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		io.WriteString(w, `{"ok":true,"version":"1.7.2"}`)
	})
	server := http.Server{Addr: *listen, Handler: http.MaxBytesHandler(mux, 4096), ReadHeaderTimeout: 10 * time.Second, IdleTimeout: 60 * time.Second, WriteTimeout: 6 * time.Minute, MaxHeaderBytes: 8192}
	log.Printf("mirror listening on %s", *listen)
	log.Fatal(server.ListenAndServe())
}
