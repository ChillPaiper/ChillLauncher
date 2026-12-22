package main

import (
	"chilllauncher/vpn/broker"
	"context"
	"flag"
	"log"
	"net/http"
	"time"
)

func main() {
	listen := flag.String("listen", "127.0.0.1:9089", "Caddy upstream")
	udp := flag.String("udp", ":3480", "UDP coordination address")
	udpHost := flag.String("udp-host", "48.103.246.183", "public UDP coordinator (must bypass HTTP proxies)")
	flag.Parse()
	server := broker.New(3480)
	server.UDPHost = *udpHost
	go func() {
		if e := server.ListenUDP(context.Background(), *udp); e != nil {
			log.Fatal(e)
		}
	}()
	httpServer := http.Server{Addr: *listen, Handler: server, ReadHeaderTimeout: 10 * time.Second, ReadTimeout: 15 * time.Second, WriteTimeout: 30 * time.Second, MaxHeaderBytes: 8192, IdleTimeout: time.Minute}
	log.Fatal(httpServer.ListenAndServe())
}
