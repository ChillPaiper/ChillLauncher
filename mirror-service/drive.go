package main

// rclone is an administrative backend. OAuth credentials never go into a
// launcher build, URL or response. Only allowlisted game resources enter Drive.
import (
	"bytes"
	"context"
	"crypto/sha1"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
	"time"
)

// Classify rclone failures without exposing raw OAuth error text or URLs.
type driveDiagnostic struct{ bytes.Buffer }

func (b *driveDiagnostic) Write(p []byte) (int, error) {
	if remaining := 65536 - b.Len(); remaining > 0 {
		if remaining < len(p) {
			b.Buffer.Write(p[:remaining])
		} else {
			b.Buffer.Write(p)
		}
	}
	return len(p), nil
}
func (b *driveDiagnostic) reason() string {
	s := strings.ToLower(b.String())
	for _, known := range []string{"ratelimitexceeded", "user rate limit exceeded", "quota exceeded", "storagequotaexceeded", "invalid_grant", "permission denied", "file already exists", "corrupted on transfer", "context deadline exceeded", "insufficientpermissions", "accessnotconfigured", "filenotfound"} {
		if strings.Contains(s, known) {
			return known
		}
	}
	if code := regexp.MustCompile(`googleapi: error ([0-9]{3})`).FindStringSubmatch(s); len(code) == 2 {
		return "Google API HTTP " + code[1]
	}
	return "rclone failed (private diagnostic text suppressed)"
}

type driveStore struct {
	cache                     *cache
	config, executable, index string
	mu                        sync.Mutex
	active                    map[string]chan struct{}
	uploads                   chan struct{}
	downloads                 chan struct{}
	reader                    *http.Client
	background                chan struct{}
}

func newDriveStore(c *cache, config, executable, sharedIndex string) (*driveStore, error) {
	info, err := os.Stat(config)
	if err != nil || !info.Mode().IsRegular() {
		return nil, errors.New("Drive config must be an ordinary file")
	}
	index := filepath.Join(c.root, "drive-index")
	if sharedIndex != "" {
		index = sharedIndex
	}
	if err := os.MkdirAll(index, 0700); err != nil {
		return nil, err
	}
	return &driveStore{cache: c, config: config, executable: executable, index: index, active: map[string]chan struct{}{}, uploads: make(chan struct{}, 2), downloads: make(chan struct{}, 16), background: make(chan struct{}, 2), reader: &http.Client{Timeout: 5 * time.Minute}}, nil
}

func driveKey(u *url.URL) string {
	// OptiFine tokens are short lived; one filename identifies the immutable JAR.
	canonical := u.String()
	if u.Hostname() == "optifine.net" && u.Path == "/downloadx" {
		canonical = "https://optifine.net/downloadx?f=" + url.QueryEscape(u.Query().Get("f"))
	}
	h := sha256.Sum256([]byte(canonical))
	return hex.EncodeToString(h[:])
}
func objectPath(v entry) string { return "objects-v1/" + v.SHA256[:2] + "/" + v.SHA256 + ".bin" }
func (d *driveStore) record(key string) (entry, bool) {
	var v entry
	f, err := os.Open(filepath.Join(d.index, key+".json"))
	if err != nil {
		return v, false
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, 8193))
	if err != nil || len(data) > 8192 || json.Unmarshal(data, &v) != nil {
		return v, false
	}
	hash, err := hex.DecodeString(v.SHA256)
	return v, err == nil && len(hash) == 32 && v.Size > 0 && v.Size <= maxFile
}
func (d *driveStore) remember(key string, v entry) error {
	data, _ := json.Marshal(v)
	f, err := os.CreateTemp(d.index, ".record-")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	_, err = f.Write(data)
	if err == nil {
		err = f.Sync()
	}
	closeErr := f.Close()
	if err == nil {
		err = closeErr
	}
	if err != nil {
		return err
	}
	return os.Rename(f.Name(), filepath.Join(d.index, key+".json"))
}
func mutableDriveSource(u *url.URL) bool {
	return isMetadata(u) && !strings.Contains(u.Path, "/objects/") && !strings.Contains(u.Path, "/packages/")
}

func (d *driveStore) openCached(u *url.URL, v entry) *os.File {
	key := driveKey(u)
	d.cache.mu.Lock()
	defer d.cache.mu.Unlock()
	local, exists := d.cache.entries[key]
	if !exists || local.SHA256 != v.SHA256 || local.Size != v.Size {
		return nil
	}
	// Open while eviction is locked. On Linux the descriptor remains readable
	// even if a later request evicts its path from the bounded cache.
	f, err := os.Open(d.cache.object(key, local))
	if err != nil {
		return nil
	}
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() != v.Size {
		f.Close()
		return nil
	}
	return f
}
func driveHeaders(w http.ResponseWriter, u *url.URL, v entry) {
	w.Header().Set("Content-Type", v.Type)
	w.Header().Set("Content-Length", fmt.Sprint(v.Size))
	w.Header().Set("X-Content-SHA256", v.SHA256)
	w.Header().Set("X-Download-Source", "Google-Drive")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Content-Security-Policy", "sandbox; default-src 'none'")
	if mutableDriveSource(u) {
		w.Header().Set("Cache-Control", "public, max-age=60")
	} else {
		w.Header().Set("Cache-Control", "public, max-age=86400")
	}
}
func (d *driveStore) ensure(ctx context.Context, u *url.URL, expectedSHA1 string) (entry, error) {
	if !d.cache.permitted(u) {
		return entry{}, upstreamStatus(451)
	}
	key := driveKey(u)
	for {
		d.mu.Lock()
		old, exists := d.record(key)
		if expectedSHA1 != "" && exists && old.SHA1 == expectedSHA1 {
			d.mu.Unlock()
			return old, nil
		}
		if expectedSHA1 == "" && exists && (!mutableDriveSource(u) || time.Since(old.Updated) < 15*time.Minute) {
			d.mu.Unlock()
			return old, nil
		}
		if done := d.active[key]; done != nil {
			d.mu.Unlock()
			select {
			case <-done:
				continue
			case <-ctx.Done():
				return entry{}, ctx.Err()
			}
		}
		done := make(chan struct{})
		d.active[key] = done
		d.mu.Unlock()
		defer func() { d.mu.Lock(); delete(d.active, key); close(done); d.mu.Unlock() }()
		select {
		case d.uploads <- struct{}{}:
		case <-ctx.Done():
			return entry{}, ctx.Err()
		}
		defer func() { <-d.uploads }()
		// Pin the cache file until rclone finishes reading it. Concurrent downloads
		// may evict other files but cannot remove this upload's source path.
		cacheKey := key
		d.cache.mu.Lock()
		d.cache.pinned[cacheKey]++
		d.cache.mu.Unlock()
		defer func() {
			d.cache.mu.Lock()
			d.cache.pinned[cacheKey]--
			if d.cache.pinned[cacheKey] == 0 {
				delete(d.cache.pinned, cacheKey)
			}
			d.cache.mu.Unlock()
		}()
		path, value, err := d.cache.get(ctx, u)
		if err != nil {
			if exists && expectedSHA1 == "" {
				return old, nil
			}
			return entry{}, err
		}
		if expectedSHA1 != "" {
			f, e := os.Open(path)
			if e != nil {
				return entry{}, e
			}
			hash := sha1.New()
			_, e = io.Copy(hash, f)
			f.Close()
			if e != nil || hex.EncodeToString(hash.Sum(nil)) != expectedSHA1 {
				return entry{}, errors.New("official SHA1 check failed before Drive upload")
			}
			value.SHA1 = expectedSHA1
		}
		// Google Drive allows duplicate directory names. Serialize rclone writes
		// across the gateway and prewarm processes before either creates folders.
		// The index directory is shared, while their source caches are separate.
		var writeLock *os.File
		for {
			writeLock, err = lockCache(d.index)
			if err == nil {
				break
			}
			select {
			case <-ctx.Done():
				return entry{}, ctx.Err()
			case <-time.After(100 * time.Millisecond):
			}
		}
		defer writeLock.Close()
		// Another process may have finished the same object while we fetched it.
		old, exists = d.record(key)
		if exists && old.SHA256 == value.SHA256 {
			if err = d.remember(key, value); err != nil {
				return entry{}, err
			}
			return value, nil
		}
		command := exec.CommandContext(ctx, d.executable, "--config", d.config, "copyto", path, "chill-drive:"+objectPath(value), "--immutable", "--checksum", "--transfers", "1", "--checkers", "1", "--drive-chunk-size", "8M", "--retries", "5", "--retries-sleep", "5s", "--low-level-retries", "10", "--tpslimit", "4", "--tpslimit-burst", "1", "--log-level", "ERROR", "--stats", "0")
		// Never echo rclone output: an OAuth failure can include credential data.
		diagnostic := &driveDiagnostic{}
		command.Stderr = diagnostic
		if err = command.Run(); err != nil {
			return entry{}, fmt.Errorf("Drive upload failed: %s: %w", diagnostic.reason(), err)
		}
		if err = d.remember(key, value); err != nil {
			return entry{}, err
		}
		return value, nil
	}
}
func (d *driveStore) serve(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		http.Error(w, "method not allowed", 405)
		return
	}
	u, err := sourceURL(r.URL.Query().Get("url"))
	if err != nil {
		http.Error(w, "unapproved source", 400)
		return
	}
	if !d.cache.permitted(u) {
		http.Error(w, "distribution permission required", http.StatusUnavailableForLegalReasons)
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 5*time.Minute)
	defer cancel()
	v, err := d.ensure(ctx, u, "")
	if err != nil {
		log.Printf("Drive resource %s unavailable: %v", u.Hostname(), err)
		http.Error(w, "Google Drive resource temporarily unavailable", 502)
		return
	}
	select {
	case d.downloads <- struct{}{}:
		defer func() { <-d.downloads }()
	case <-ctx.Done():
		http.Error(w, "Drive gateway busy; retry shortly", 503)
		return
	}
	if cached := d.openCached(u, v); cached != nil {
		defer cached.Close()
		// Upload completion was confirmed by ensure. Reuse its verified bytes
		// instead of making Google send the same large file back to the VPS.
		driveHeaders(w, u, v)
		w.Header().Set("X-Drive-Cache", "HIT")
		http.ServeContent(w, r, filepath.Base(u.Path), v.Updated, cached)
		return
	}
	var response *http.Response
	for attempt := 0; attempt < 4; attempt++ {
		request, e := http.NewRequestWithContext(ctx, r.Method, "http://127.0.0.1:9090/"+objectPath(v), nil)
		if e != nil {
			err = e
			break
		}
		response, err = d.reader.Do(request)
		if err == nil && response.StatusCode == http.StatusOK {
			break
		}
		if response != nil {
			response.Body.Close()
		}
		select {
		case <-ctx.Done():
			err = ctx.Err()
		case <-time.After(time.Second):
		}
		if ctx.Err() != nil {
			break
		}
	}
	if err != nil || response == nil || response.StatusCode != http.StatusOK || (response.ContentLength >= 0 && response.ContentLength != v.Size) {
		if response != nil {
			response.Body.Close()
		}
		http.Error(w, "Drive download temporarily unavailable", 502)
		return
	}
	defer response.Body.Close()
	driveHeaders(w, u, v)
	w.Header().Set("X-Drive-Cache", "MISS")
	if r.Method == http.MethodGet {
		_, _ = io.Copy(w, io.LimitReader(response.Body, v.Size))
	}
}

// Fill Drive without holding the entire download set on the small VPS disk.
// Each verified file is uploaded before the next files reuse the bounded cache.
func (d *driveStore) prewarm(path string) error {
	f, err := os.Open(path)
	if err != nil {
		return err
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, 16<<20+1))
	if err != nil || len(data) > 16<<20 {
		return errors.New("inventory too large")
	}
	var list inventory
	if json.Unmarshal(data, &list) != nil || list.Format != 1 || len(list.Files) == 0 || len(list.Files) > 50000 {
		return errors.New("invalid Drive inventory")
	}
	for _, item := range list.Files {
		if _, err := sourceURL(item.URL); err != nil {
			return err
		}
		sha, err := hex.DecodeString(item.SHA1)
		if err != nil || len(sha) != 20 || item.Size < 0 || item.Size > maxFile {
			return errors.New("invalid inventory hash or size")
		}
	}
	var failures, done int
	var progress sync.Mutex
	var workers sync.WaitGroup
	jobs := make(chan inventoryFile)
	for worker := 0; worker < 2; worker++ {
		workers.Add(1)
		go func() {
			defer workers.Done()
			for item := range jobs {
				u, _ := sourceURL(item.URL)
				ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
				expected := item.SHA1
				if mutableDriveSource(u) {
					// An administrative snapshot cannot pin a live catalogue hash.
					expected = ""
				}
				value, e := d.ensure(ctx, u, expected)
				cancel()
				progress.Lock()
				done++
				if e != nil || (expected != "" && item.Size > 0 && value.Size != item.Size) {
					failures++
					if e == nil {
						e = fmt.Errorf("size mismatch: got %d, expected %d", value.Size, item.Size)
					}
					log.Printf("Drive prewarm failed: resource %d of %d (%s): %v", done, len(list.Files), u.Hostname(), e)
				}
				if done%50 == 0 || done == len(list.Files) {
					log.Printf("Drive prewarm %d/%d; failures=%d", done, len(list.Files), failures)
				}
				progress.Unlock()
			}
		}()
	}
	for _, item := range list.Files {
		jobs <- item
	}
	close(jobs)
	workers.Wait()
	if failures > 0 {
		return fmt.Errorf("%d Drive resources need a retry", failures)
	}
	return nil
}
