package main

import (
	"context"
	"crypto/sha1"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"time"
)

type inventoryFile struct {
	URL  string `json:"url"`
	SHA1 string `json:"sha1"`
	Size int64  `json:"size"`
	Kind string `json:"kind"`
}
type inventory struct {
	Format   int             `json:"format"`
	Versions []string        `json:"versions"`
	Files    []inventoryFile `json:"files"`
}

// Prewarm is an explicit administrative operation. Check permissions and total
// capacity for the entire list before writing even the first new artifact.
func (c *cache) prewarm(path string) error {
	file, e := os.Open(path)
	if e != nil {
		return e
	}
	defer file.Close()
	bytes, e := io.ReadAll(io.LimitReader(file, 16<<20+1))
	if e != nil || len(bytes) > 16<<20 {
		return errors.New("inventory exceeds 16 MiB")
	}
	var list inventory
	if json.Unmarshal(bytes, &list) != nil || list.Format != 1 || len(list.Files) == 0 || len(list.Files) > 50000 {
		return errors.New("invalid prewarm inventory")
	}
	var total int64
	seen := map[string]bool{}
	for _, item := range list.Files {
		u, e := sourceURL(item.URL)
		if e != nil {
			return e
		}
		if !c.permitted(u) {
			return fmt.Errorf("distribution permission required: %s", u.Hostname())
		}
		hash, e := hex.DecodeString(item.SHA1)
		if e != nil || len(hash) != 20 || item.Size < 0 || item.Size > maxFile || seen[item.URL] {
			return errors.New("invalid or duplicate inventory artifact")
		}
		seen[item.URL] = true
		total += item.Size
		if item.Size == 0 {
			total += 256 << 10
		} // Conservative allowance for small metadata.
	}
	if total+(64<<20) > c.limit {
		return fmt.Errorf("inventory needs at least %d cache bytes; configured %d", total+(64<<20), c.limit)
	}
	free, e := freeSpace(c.root)
	if e != nil {
		return e
	}
	var existing int64
	for _, value := range c.entries {
		existing += value.Size
	}
	if free+existing-total < 1<<30 {
		return errors.New("not enough free disk space for full inventory and 1 GiB reserve")
	}
	for index, item := range list.Files {
		u, _ := sourceURL(item.URL)
		ctx, cancel := context.WithTimeout(context.Background(), 6*time.Minute)
		path, value, e := c.get(ctx, u)
		cancel()
		if e != nil {
			return fmt.Errorf("artifact %d: %w", index, e)
		}
		f, e := os.Open(path)
		if e != nil {
			return e
		}
		hash := sha1.New()
		_, e = io.Copy(hash, f)
		f.Close()
		if e != nil || hex.EncodeToString(hash.Sum(nil)) != item.SHA1 || (item.Size > 0 && value.Size != item.Size) {
			return fmt.Errorf("artifact %d: official integrity check failed", index)
		}
		if index%50 == 0 || index == len(list.Files)-1 {
			fmt.Printf("Verified %d/%d artifacts\n", index+1, len(list.Files))
		}
	}
	return nil
}
