//go:build linux && amd64

// Этот процесс не открывает административных портов. Родитель chillctl владеет stdin.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"flag"
	"os"
	"sync"
	"time"

	"chilllauncher/vpn/adapter"
	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/client"
	"chilllauncher/vpn/protocol"
)

func main() {
	port := flag.Uint("port", 25565, "Minecraft port")
	persistent := flag.Bool("persistent", false, "read the server registration secret from the first stdin message")
	tickets := flag.Bool("tickets", false, "one-time direct-only invitations using the v1 room coordinator")
	limit := flag.Uint("coordinator-timeout", 0, "seconds without coordinator; 0 preserves established channels")
	signed := flag.String("profile", "", "signed Minecraft server metadata")
	flag.Parse()
	if *port > 65535 || !protocol.ValidGamePort(uint16(*port)) || *limit > 4294967295 {
		os.Exit(2)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	var mu sync.Mutex
	send := func(value any) {
		mu.Lock()
		defer mu.Unlock()
		if json.NewEncoder(os.Stdout).Encode(value) != nil {
			cancel()
		}
	}
	reader := bufio.NewScanner(os.Stdin)
	reader.Buffer(make([]byte, 1024), 1024)
	var registration struct{ Type, Secret string }
	if *persistent {
		if *tickets || !reader.Scan() || json.Unmarshal(reader.Bytes(), &registration) != nil || registration.Type != "register" {
			send(map[string]string{"state": "error", "error": "Неверный запрос регистрации комнаты"})
			os.Exit(2)
		}
		if _, err := broker.ServerCode(registration.Secret); err != nil {
			send(map[string]string{"state": "error", "error": "Не удалось прочитать ключ комнаты"})
			os.Exit(2)
		}
	}
	inv := make(chan broker.Invitation)
	go func() {
		defer cancel()
		for reader.Scan() {
			var v broker.Invitation
			if json.Unmarshal(reader.Bytes(), &v) != nil || v.Type != "invite" {
				return
			}
			select {
			case inv <- v:
			case <-ctx.Done():
				return
			case <-time.After(5 * time.Second):
				send(broker.Invitation{Type: "invite", ID: v.ID, Error: "Координатор недоступен"})
			}
		}
	}()
	err := client.Run(ctx, client.Config{Mode: "host", Registration: registration.Secret, Tickets: *tickets, DirectOnly: true, SignedProfile: *signed, Port: uint16(*port),
		CoordinatorTimeout: time.Duration(*limit) * time.Second, Factory: adapter.OpenServer, Invites: inv,
		OnInvite: func(v broker.Invitation) { send(v) },
		OnStatus: func(s client.Status) { s.Code = ""; s.Members = nil; send(s) },
	})
	if err != nil && ctx.Err() == nil {
		send(map[string]string{"state": "error", "error": err.Error()})
		os.Exit(1)
	}
}
