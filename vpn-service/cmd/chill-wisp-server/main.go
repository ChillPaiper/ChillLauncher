// chill-wisp-server is the launcher's own GUST/WISP relay. It runs on the VPS
// behind Caddy and only reaches the official Minecraft download hosts.
package main

import (
	"chilllauncher/vpn/wisp"
	"flag"
	"log"
	"net/http"
	"time"
)

func main() {
	listen := flag.String("listen", "127.0.0.1:9090", "Caddy upstream")
	perSource := flag.Int("per-source", 32, "concurrent connections per client address")
	maxClients := flag.Int("max-clients", 512, "concurrent connections in total")
	flag.Parse()
	server := wisp.New()
	server.PerSource = *perSource
	server.MaxClients = *maxClients
	httpServer := http.Server{Addr: *listen, Handler: server, ReadHeaderTimeout: 10 * time.Second, MaxHeaderBytes: 8192}
	log.Fatal(httpServer.ListenAndServe())
}
