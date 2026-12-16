//go:build linux

package client

import (
	"context"
	"os"
	"path/filepath"
	"strconv"
	"strings"
)

// Minecraft's own LAN announcement wins. For a dedicated server match a
// listening socket to a local Java process visible to the current user.
func listeningJavaPort(ctx context.Context) uint16 {
	entries, err := os.ReadDir("/proc")
	if err != nil {
		return 0
	}
	sockets := map[string]bool{}
	for _, entry := range entries {
		if ctx.Err() != nil {
			return 0
		}
		if _, err := strconv.Atoi(entry.Name()); err != nil {
			continue
		}
		dir := filepath.Join("/proc", entry.Name())
		exe, err := os.Readlink(filepath.Join(dir, "exe"))
		if err != nil || filepath.Base(exe) != "java" {
			continue
		}
		files, _ := os.ReadDir(filepath.Join(dir, "fd"))
		for _, file := range files {
			if ctx.Err() != nil {
				return 0
			}
			link, err := os.Readlink(filepath.Join(dir, "fd", file.Name()))
			if err == nil && strings.HasPrefix(link, "socket:[") && strings.HasSuffix(link, "]") {
				sockets[link[8:len(link)-1]] = true
			}
		}
	}
	if len(sockets) == 0 {
		return 0
	}
	var tables []string
	for _, name := range []string{"tcp", "tcp6"} {
		data, err := os.ReadFile(filepath.Join("/proc/self/net", name))
		if err == nil {
			tables = append(tables, string(data))
		}
	}
	return javaPort(sockets, tables...)
}
