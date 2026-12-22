package main

import (
	"context"
	"encoding/hex"
	"errors"
	"io"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"strings"
	"sync"
	"time"
)

// Only content-addressed resources can use a community mirror. Their hash is
// part of the original Mojang URL, rather than supplied by that mirror.
func contentSHA1(u *url.URL) string {
	parts := strings.Split(strings.Trim(u.Path, "/"), "/")
	var value string
	if u.Hostname() == "resources.download.minecraft.net" && len(parts) == 2 {
		value = parts[1]
	}
	if strings.HasSuffix(u.Hostname(), ".mojang.com") {
		for i, part := range parts {
			if (part == "objects" || part == "packages") && i+1 < len(parts) {
				value = parts[i+1]
				break
			}
		}
	}
	decoded, err := hex.DecodeString(value)
	if err != nil || len(decoded) != 20 {
		return ""
	}
	return strings.ToLower(value)
}
func bmclURL(u *url.URL) *url.URL {
	copy := *u
	copy.Host = "bmclapi2.bangbang93.com"
	if contentSHA1(u) != "" && u.Hostname() == "resources.download.minecraft.net" {
		copy.Path = "/assets" + u.Path
	} else if contentSHA1(u) == "" {
		if !strings.HasSuffix(u.Path, ".jar") {
			return nil
		}
		switch u.Hostname() {
		case "libraries.minecraft.net", "maven.fabricmc.net", "maven.minecraftforge.net":
			copy.Path = "/maven" + u.Path
		case "files.minecraftforge.net":
			copy.Path = "/maven/" + strings.TrimPrefix(strings.TrimPrefix(u.Path, "/"), "maven/")
		case "maven.neoforged.net":
			copy.Path = "/maven/" + strings.TrimPrefix(strings.TrimPrefix(u.Path, "/"), "releases/")
		default:
			return nil
		}
	}
	return &copy
}
func (c *cache) officialSHA1(ctx context.Context, source *url.URL) (string, error) {
	ctx, done := context.WithTimeout(ctx, 8*time.Second)
	defer done()
	sidecar := *source
	sidecar.Path += ".sha1"
	request, _ := http.NewRequestWithContext(ctx, http.MethodGet, sidecar.String(), nil)
	response, err := c.client.Do(request)
	if err != nil {
		return "", err
	}
	defer response.Body.Close()
	if response.StatusCode != 200 {
		return "", errors.New("official checksum is unavailable")
	}
	data, err := io.ReadAll(io.LimitReader(response.Body, 129))
	if err != nil || len(data) > 128 {
		return "", errors.New("invalid official checksum")
	}
	value := strings.ToLower(strings.TrimSpace(string(data)))
	decoded, err := hex.DecodeString(value)
	if err != nil || len(decoded) != 20 {
		return "", errors.New("invalid official SHA1")
	}
	return value, nil
}

var reservedIPs = []netip.Prefix{
	netip.MustParsePrefix("0.0.0.0/8"), netip.MustParsePrefix("100.64.0.0/10"),
	netip.MustParsePrefix("192.0.0.0/24"), netip.MustParsePrefix("192.0.2.0/24"),
	netip.MustParsePrefix("192.88.99.0/24"), netip.MustParsePrefix("198.18.0.0/15"),
	netip.MustParsePrefix("198.51.100.0/24"), netip.MustParsePrefix("203.0.113.0/24"),
	netip.MustParsePrefix("240.0.0.0/4"), netip.MustParsePrefix("2001::/23"),
	netip.MustParsePrefix("2001:db8::/32"), netip.MustParsePrefix("2002::/16"),
	netip.MustParsePrefix("3fff::/20"),
}

func communityAddress(ip netip.Addr) bool {
	ip = ip.Unmap()
	if !ip.IsGlobalUnicast() || ip.IsPrivate() || ip.Zone() != "" {
		return false
	}
	// Only public IPv6 unicast space, excluding translation/transition ranges.
	if ip.Is6() && !netip.MustParsePrefix("2000::/3").Contains(ip) {
		return false
	}
	for _, block := range reservedIPs {
		if block.Contains(ip) {
			return false
		}
	}
	return true
}

// BMCLAPI selects volunteer HTTPS nodes. Resolve and connect only to public
// addresses on every redirect, so a mirror response cannot reach the VPS LAN.
func communityClient() *http.Client {
	transport := &http.Transport{MaxIdleConns: 16, IdleConnTimeout: time.Minute,
		TLSHandshakeTimeout: 8 * time.Second, ResponseHeaderTimeout: 12 * time.Second}
	transport.DialContext = func(ctx context.Context, network, address string) (net.Conn, error) {
		host, port, err := net.SplitHostPort(address)
		if err != nil {
			return nil, err
		}
		if port != "443" {
			return nil, errors.New("unapproved mirror port")
		}
		ips, err := net.DefaultResolver.LookupNetIP(ctx, "ip", host)
		if err != nil {
			return nil, err
		}
		for _, ip := range ips {
			ip = ip.Unmap()
			if !communityAddress(ip) {
				continue
			}
			conn, err := (&net.Dialer{Timeout: 8 * time.Second}).DialContext(ctx, network, net.JoinHostPort(ip.String(), port))
			if err == nil {
				return conn, nil
			}
		}
		return nil, errors.New("mirror did not resolve to a reachable public address")
	}
	return &http.Client{Timeout: 90 * time.Second, Transport: transport,
		CheckRedirect: func(r *http.Request, via []*http.Request) error {
			if len(via) > 4 || r.URL.Scheme != "https" || r.URL.User != nil || (r.URL.Port() != "" && r.URL.Port() != "443") {
				return errors.New("unsafe mirror redirect")
			}
			return nil
		}}
}

// Finish the full transfer and checksum before choosing a winner; a mirror
// with fast headers and a stalled body must not hold up the player.
func (c *cache) fetch(ctx context.Context, u *url.URL, key string) (string, entry, error) {
	ctx, cancel := context.WithCancel(ctx)
	var workers sync.WaitGroup
	defer func() { cancel(); workers.Wait() }()
	type result struct {
		path  string
		value entry
		err   error
	}
	candidates := []struct {
		url    *url.URL
		client *http.Client
		delay  time.Duration
	}{{u, c.client, 0}}
	if mirror := bmclURL(u); mirror != nil {
		candidates = append(candidates, struct {
			url    *url.URL
			client *http.Client
			delay  time.Duration
		}{mirror, c.community, 2 * time.Second})
	}
	// A verified Drive record also provides an independent candidate. The local
	// rclone reader holds the private credentials; no public URL contains them.
	if c.drive != nil {
		if record, exists := c.drive.record(driveKey(u)); exists && !mutableDriveSource(u) {
			remote, _ := url.Parse("http://127.0.0.1:9090/" + objectPath(record))
			candidates = append(candidates, struct {
				url    *url.URL
				client *http.Client
				delay  time.Duration
			}{remote, c.drive.reader, 2 * time.Second})
		}
	}
	// All workers may finish after the caller has accepted the winning result.
	results := make(chan result, len(candidates))
	for _, candidate := range candidates {
		workers.Add(1)
		go func(target *url.URL, client *http.Client, delay time.Duration) {
			defer workers.Done()
			if delay > 0 {
				select {
				case <-ctx.Done():
					results <- result{err: ctx.Err()}
					return
				case <-time.After(delay):
				}
			}
			expected := contentSHA1(u)
			if target.Hostname() == "bmclapi2.bangbang93.com" && expected == "" {
				var err error
				expected, err = c.officialSHA1(ctx, u)
				if err != nil {
					results <- result{err: err}
					return
				}
			}
			path, value, err := c.fetchFrom(ctx, cancel, u, target, key, expected, client)
			results <- result{path, value, err}
		}(candidate.url, candidate.client, candidate.delay)
	}
	var first error
	for range candidates {
		value := <-results
		if value.err == nil {
			return value.path, value.value, nil
		}
		if first == nil {
			first = value.err
		}
	}
	return "", entry{}, first
}

// Serving must not wait for the Google API upload. Populate Drive separately
// with a bounded queue; the administrative prewarm continues filling the set.
func (d *driveStore) serveFast(w http.ResponseWriter, r *http.Request) {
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
	_, value, err := d.cache.get(r.Context(), u)
	if err != nil {
		var status upstreamStatus
		if errors.As(err, &status) && status == 404 {
			http.Error(w, "resource not found", 404)
			return
		}
		http.Error(w, "download sources temporarily unavailable", 502)
		return
	}
	f := d.openCached(u, value)
	if f == nil {
		http.Error(w, "cache busy; retry shortly", 503)
		return
	}
	defer f.Close()
	driveHeaders(w, u, value)
	w.Header().Set("X-Download-Source", "ChillLauncher-cache")
	w.Header().Set("X-Available-Sources", "Mojang, Google-Drive, BMCLAPI")
	http.ServeContent(w, r, "download", value.Updated, f)
	if old, exists := d.record(driveKey(u)); exists && old.SHA256 == value.SHA256 {
		return
	}
	select {
	case d.background <- struct{}{}:
		go func() {
			defer func() { <-d.background }()
			ctx, done := context.WithTimeout(context.Background(), 5*time.Minute)
			defer done()
			_, _ = d.ensure(ctx, u, value.SHA1)
		}()
	default:
	}
}
