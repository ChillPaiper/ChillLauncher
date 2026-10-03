package main

import (
	"context"
	"encoding/json"
	"encoding/xml"
	"errors"
	"io"
	"net/http"
	"net/url"
	"os"
	"regexp"
	"strings"
	"time"
)

var component = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._+\-]{0,126}[A-Za-z0-9]$`)

type loader struct {
	Version   string `json:"version"`
	Installer string `json:"installer,omitempty"`
	Filename  string `json:"filename,omitempty"`
	Forge     string `json:"forge,omitempty"`
}
type available struct {
	Minecraft string            `json:"minecraft"`
	Checked   time.Time         `json:"checked"`
	Loaders   map[string]loader `json:"loaders"`
	Errors    map[string]string `json:"errors,omitempty"`
}

func forgeCoordinate(mc, version string, all []string) string {
	exact := mc + "-" + version
	for _, v := range all {
		if v == exact {
			return v
		}
	}
	for _, v := range all {
		if strings.HasPrefix(v, exact+"-") {
			return v
		}
	}
	return ""
}
func forgeURL(coordinate string) string {
	return "https://maven.minecraftforge.net/net/minecraftforge/forge/" + coordinate + "/forge-" + coordinate + "-installer.jar"
}

var heading = regexp.MustCompile(`(?s)<h2>\s*Minecraft ([^<]+)</h2>(.*?)(?:<h2>|$)`)
var rows = regexp.MustCompile(`(?s)<tr\b[^>]*>(.*?)</tr>`)
var filename = regexp.MustCompile(`adloadx\?f=((?:preview_)?OptiFine_[A-Za-z0-9_.]+\.jar)`)
var forgeCell = regexp.MustCompile(`(?s)<td[^>]*class=['"][^'"]*colForge[^'"]*['"][^>]*>(.*?)</td>`)
var tags = regexp.MustCompile(`<[^>]+>`)
var forgeNumber = regexp.MustCompile(`\b\d+\.\d+\.\d+(?:\.\d+)?\b`)
var forgeBuild = regexp.MustCompile(`#(\d{3,5})\b`)

func optifineFor(html, mc string) (loader, bool) {
	// Split at exact headings, then examine each complete row. This avoids taking
	// a Forge compatibility number from another OptiFine release or MC version.
	marker := "<h2>Minecraft " + mc + "</h2>"
	start := strings.Index(html, marker)
	if start < 0 {
		return loader{}, false
	}
	section := html[start+len(marker):]
	if end := strings.Index(section, "<h2>"); end >= 0 {
		section = section[:end]
	}
	var preview *loader
	for _, row := range rows.FindAllStringSubmatch(section, -1) {
		name := filename.FindStringSubmatch(row[1])
		if name == nil {
			continue
		}
		clean := strings.TrimPrefix(name[1], "preview_")
		if !strings.HasPrefix(clean, "OptiFine_"+mc+"_") {
			continue
		}
		item := loader{Version: strings.TrimSuffix(strings.TrimPrefix(clean, "OptiFine_"+mc+"_"), ".jar"), Filename: name[1]}
		if cell := forgeCell.FindStringSubmatch(row[1]); cell != nil {
			text := tags.ReplaceAllString(cell[1], " ")
			item.Forge = forgeNumber.FindString(text)
			if item.Forge == "" {
				if match := forgeBuild.FindStringSubmatch(text); match != nil {
					item.Forge = "#" + match[1]
				}
			}
		}
		if !strings.HasPrefix(name[1], "preview_") {
			return item, true
		}
		if preview == nil {
			copy := item
			preview = &copy
		}
	}
	if preview != nil {
		return *preview, true
	}
	return loader{}, false
}
func (c *cache) text(ctx context.Context, raw string) (string, error) {
	u, e := sourceURL(raw)
	if e != nil {
		return "", e
	}
	path, _, e := c.get(ctx, u)
	if e != nil {
		return "", e
	}
	f, e := os.Open(path)
	if e != nil {
		return "", e
	}
	defer f.Close()
	data, e := io.ReadAll(io.LimitReader(f, maxMetadata))
	return string(data), e
}
func (c *cache) installerExists(ctx context.Context, raw string) bool {
	u, e := sourceURL(raw)
	if e != nil {
		return false
	}
	r, e := http.NewRequestWithContext(ctx, "HEAD", u.String(), nil)
	if e != nil {
		return false
	}
	resp, e := c.client.Do(r)
	if e != nil {
		return false
	}
	resp.Body.Close()
	return resp.StatusCode == 200
}
func (c *cache) availability(ctx context.Context, mc string) (available, error) {
	if !component.MatchString(mc) || strings.Contains(mc, "..") {
		return available{}, errors.New("invalid Minecraft version")
	}
	var manifest struct {
		Versions []struct {
			ID string `json:"id"`
		} `json:"versions"`
	}
	if e := c.json(ctx, "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json", &manifest); e != nil {
		return available{}, errors.New("Minecraft catalog unavailable")
	}
	found := false
	for _, version := range manifest.Versions {
		if version.ID == mc {
			found = true
			break
		}
	}
	if !found {
		return available{}, errors.New("unknown Minecraft version")
	}
	out := available{Minecraft: mc, Checked: time.Now().UTC(), Loaders: map[string]loader{"vanilla": {Version: mc}}, Errors: map[string]string{}}
	// Metadata cache coalesces concurrent downloads. A failure is explicit rather
	// than interpreted as 'unsupported'; installed variants remain usable offline.
	var fabric []struct {
		Loader struct {
			Version string `json:"version"`
			Stable  bool   `json:"stable"`
		} `json:"loader"`
	}
	if e := c.json(ctx, "https://meta.fabricmc.net/v2/versions/loader/"+url.PathEscape(mc), &fabric); e != nil {
		var status upstreamStatus
		if !errors.As(e, &status) || status != 404 {
			out.Errors["fabric"] = "catalog unavailable"
		}
	} else {
		for _, f := range fabric {
			if component.MatchString(f.Loader.Version) {
				out.Loaders["fabric"] = loader{Version: f.Loader.Version}
				break
			}
		}
	}
	var promos struct {
		Promos map[string]string `json:"promos"`
	}
	promotionsErr := c.json(ctx, "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json", &promos)
	maven, e := c.text(ctx, "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml")
	var metadata struct {
		Versioning struct {
			Versions []string `xml:"versions>version"`
		} `xml:"versioning"`
	}
	if e == nil {
		e = xml.Unmarshal([]byte(maven), &metadata)
	}
	if promotionsErr != nil || e != nil {
		out.Errors["forge"] = "catalog unavailable"
	} else {
		for _, kind := range []string{"latest", "recommended"} {
			v := promos.Promos[mc+"-"+kind]
			if !component.MatchString(v) {
				continue
			}
			coordinate := forgeCoordinate(mc, v, metadata.Versioning.Versions)
			if coordinate != "" && c.installerExists(ctx, forgeURL(coordinate)) {
				out.Loaders["forge"] = loader{Version: strings.TrimPrefix(coordinate, mc+"-"), Installer: forgeURL(coordinate)}
				break
			}
		}
	}
	var neo struct {
		Versions []string `json:"versions"`
	}
	if e := c.json(ctx, "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge", &neo); e != nil {
		out.Errors["neoforge"] = "catalog unavailable"
	} else if mc != "1.20.1" {
		prefix := strings.TrimPrefix(mc, "1.")
		if !strings.Contains(prefix, ".") {
			prefix += ".0"
		}
		prefix += "."
		for i := len(neo.Versions) - 1; i >= 0; i-- {
			v := neo.Versions[i]
			if strings.HasPrefix(v, prefix) && component.MatchString(v) {
				u := "https://maven.neoforged.net/releases/net/neoforged/neoforge/" + v + "/neoforge-" + v + "-installer.jar"
				if c.installerExists(ctx, u) {
					out.Loaders["neoforge"] = loader{Version: v, Installer: u}
					break
				}
			}
		}
	}
	html, e := c.text(ctx, "https://optifine.net/downloads")
	if e != nil {
		out.Errors["optifine"] = "catalog unavailable"
		out.Errors["forgeoptifine"] = "catalog unavailable"
	} else if opt, ok := optifineFor(html, mc); ok {
		out.Loaders["optifine"] = opt
		if opt.Forge != "" {
			coordinate := optifineForgeCoordinate(mc, opt.Forge, metadata.Versioning.Versions)
			if coordinate != "" && c.installerExists(ctx, forgeURL(coordinate)) {
				combined := opt
				combined.Forge = strings.TrimPrefix(coordinate, mc+"-")
				combined.Installer = forgeURL(coordinate)
				out.Loaders["forgeoptifine"] = combined
			}
		}
	}
	if len(out.Errors) == 0 {
		out.Errors = nil
	}
	return out, nil
}

func optifineForgeCoordinate(mc, required string, all []string) string {
	if !strings.HasPrefix(required, "#") {
		return forgeCoordinate(mc, required, all)
	}
	build := strings.TrimPrefix(required, "#")
	chosen := ""
	for _, coordinate := range all {
		if !strings.HasPrefix(coordinate, mc+"-") {
			continue
		}
		version := strings.Split(strings.TrimPrefix(coordinate, mc+"-"), "-")[0]
		if !strings.HasSuffix(version, "."+build) {
			continue
		}
		// The old table gives only a build number. Never guess across ambiguous
		// artifacts: prefer the unsuffixed coordinate or the matching MC suffix.
		if coordinate != mc+"-"+version && coordinate != mc+"-"+version+"-"+mc {
			continue
		}
		if chosen != "" && chosen != coordinate {
			return ""
		}
		chosen = coordinate
	}
	return chosen
}

func (c *cache) cachedAvailability(ctx context.Context, mc string) (available, error) {
	if !component.MatchString(mc) || strings.Contains(mc, "..") {
		return available{}, errors.New("invalid Minecraft version")
	}
	for {
		c.mu.Lock()
		old, exists := c.catalogs[mc]
		ttl := 15 * time.Minute
		if len(old.Errors) != 0 {
			ttl = time.Minute
		}
		if exists && time.Since(old.Checked) < ttl {
			c.mu.Unlock()
			return old, nil
		}
		if done := c.catalogActive[mc]; done != nil {
			c.mu.Unlock()
			select {
			case <-done:
				continue
			case <-ctx.Done():
				return available{}, ctx.Err()
			}
		}
		if len(c.catalogActive) >= 16 {
			c.mu.Unlock()
			return available{}, errors.New("catalog busy")
		}
		done := make(chan struct{})
		c.catalogActive[mc] = done
		c.mu.Unlock()
		defer func() { c.mu.Lock(); delete(c.catalogActive, mc); close(done); c.mu.Unlock() }()
		select {
		case c.catalogSlots <- struct{}{}:
		case <-ctx.Done():
			return available{}, ctx.Err()
		}
		defer func() { <-c.catalogSlots }()
		result, e := c.availability(ctx, mc)
		if e != nil {
			return available{}, e
		}
		c.mu.Lock()
		if len(c.catalogs) >= 1024 && !exists {
			oldest := ""
			var at time.Time
			for key, value := range c.catalogs {
				if oldest == "" || value.Checked.Before(at) {
					oldest, at = key, value.Checked
				}
			}
			delete(c.catalogs, oldest)
		}
		c.catalogs[mc] = result
		c.mu.Unlock()
		return result, nil
	}
}
func (c *cache) serveLoaders(w http.ResponseWriter, r *http.Request) {
	if r.Method != "GET" {
		http.Error(w, "method not allowed", 405)
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 50*time.Second)
	defer cancel()
	value, e := c.cachedAvailability(ctx, r.URL.Query().Get("version"))
	if e != nil {
		http.Error(w, "Minecraft catalog temporarily unavailable or version unknown", 503)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "public, max-age=300")
	_ = json.NewEncoder(w).Encode(value)
}
