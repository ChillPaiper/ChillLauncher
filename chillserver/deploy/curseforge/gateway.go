package main

import (
	"log"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"time"
)

// The standalone Linux service only ships gateway.go and curseforge.go.
// The full mirror provides the same helper in disk_linux.go.
func freeSpace(path string) (int64, error) {
	var stats syscall.Statfs_t
	if err := syscall.Statfs(path, &stats); err != nil {
		return 0, err
	}
	return int64(stats.Bavail) * int64(stats.Bsize), nil
}

func gateway(cf *curseForge) http.Handler {
	const host = "download.chillpaiper.ru"
	slots := make(chan struct{}, 48)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !strings.EqualFold(strings.TrimSuffix(r.Host, ":443"), host) || !strings.HasPrefix(r.URL.Path, cfPrefix) {
			http.NotFound(w, r)
			return
		}
		select {
		case slots <- struct{}{}:
			defer func() { <-slots }()
		default:
			http.Error(w, "busy", http.StatusTooManyRequests)
			return
		}
		cf.serve(w, r)
	})
}

func main() {
	dir := os.Getenv("CREDENTIALS_DIRECTORY")
	if dir == "" {
		log.Fatal("missing systemd credentials")
	}
	cf := newCurseForge(filepath.Join(dir, "curseforge.key"))
	if cf.key() == "" {
		log.Fatal("missing CurseForge key")
	}
	server := &http.Server{
		Addr:              "127.0.0.1:9088",
		Handler:           gateway(cf),
		ReadHeaderTimeout: 10 * time.Second,
		ReadTimeout:       30 * time.Second,
		IdleTimeout:       60 * time.Second,
		WriteTimeout:      10 * time.Minute,
		MaxHeaderBytes:    32768,
	}
	log.Fatal(server.ListenAndServe())
}
