// Windows uses UAC. Linux requests permission only for TUN setup. The control channel is the
// launcher's authenticated loopback connection, and it exits when that closes.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"net"
	"os"
	"sync"
	"time"

	"chilllauncher/vpn/adapter"
	"chilllauncher/vpn/broker"
	"chilllauncher/vpn/client"
)

type bootstrap struct {
	Port  uint16 `json:"port"`
	Token string `json:"token"`
}
type command struct {
	Ticket     string          `json:"ticket,omitempty"`
	DirectOnly bool            `json:"directOnly,omitempty"`
	Type       string          `json:"type"`
	Mode       string          `json:"mode,omitempty"`
	Code       string          `json:"code,omitempty"`
	Port       uint16          `json:"port,omitempty"`
	Profile    *broker.Profile `json:"profile,omitempty"`
	Generation uint64          `json:"generation,omitempty"`
}

func main() {
	adapter.HandleSetup()
	config := flag.String("control-file", "", "private launcher bootstrap file")
	flag.Parse()
	if e := serve(*config); e != nil {
		os.Exit(1)
	}
}
func serve(path string) error {
	info, e := os.Lstat(path)
	if e != nil || !info.Mode().IsRegular() || info.Size() > 4096 {
		return errors.New("invalid control file")
	}
	data, e := os.ReadFile(path)
	if e != nil {
		return e
	}
	var cfg bootstrap
	if json.Unmarshal(data, &cfg) != nil || cfg.Port == 0 || len(cfg.Token) != 64 {
		return errors.New("invalid control bootstrap")
	}
	conn, e := net.DialTimeout("tcp4", fmt.Sprintf("127.0.0.1:%d", cfg.Port), 15*time.Second)
	if e != nil {
		return e
	}
	defer conn.Close()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	var write sync.Mutex
	send := func(v any) {
		bytes, e := json.Marshal(v)
		if e != nil {
			return
		}
		write.Lock()
		defer write.Unlock()
		_ = conn.SetWriteDeadline(time.Now().Add(10 * time.Second))
		if _, e = conn.Write(append(bytes, '\n')); e != nil {
			cancel()
		}
	}
	send(map[string]string{"type": "authenticate", "token": cfg.Token})
	cfg.Token = ""
	data = nil
	var active context.CancelFunc
	var done chan struct{}
	stop := func() error {
		if active != nil {
			active()
			select {
			case <-done:
			case <-time.After(40 * time.Second):
				return errors.New("previous room adapter did not stop")
			}
			active = nil
		}
		return nil
	}
	defer func() { _ = stop() }()
	go func() { <-ctx.Done(); conn.Close() }()
	scanner := bufio.NewScanner(conn)
	scanner.Buffer(make([]byte, 4096), 8192)
	for {
		_ = conn.SetReadDeadline(time.Now().Add(90 * time.Second))
		if !scanner.Scan() {
			break
		}
		var message command
		if json.Unmarshal(scanner.Bytes(), &message) != nil {
			return errors.New("invalid control command")
		}
		switch message.Type {
		case "ping":
			send(map[string]string{"type": "pong"})
		case "leave":
			if e := stop(); e != nil {
				return e
			}
			send(map[string]any{"type": "status", "state": "idle", "generation": message.Generation})
		case "shutdown":
			return nil
		case "start":
			if e := stop(); e != nil {
				return e
			}
			runCtx, runCancel := context.WithCancel(ctx)
			active = runCancel
			done = make(chan struct{})
			completed := done
			send(map[string]any{"type": "status", "state": "connecting", "directOnly": message.DirectOnly, "mode": message.Mode, "generation": message.Generation})
			go func(message command) {
				defer close(completed)
				err := client.Run(runCtx, client.Config{Ticket: message.Ticket, DirectOnly: message.DirectOnly, Mode: message.Mode, Code: message.Code, Port: message.Port, Profile: message.Profile, Factory: func(slot byte, port uint16) (client.Device, error) {
					if message.DirectOnly {
						return adapter.CreateServerGuestContext(runCtx, slot, port)
					}
					return adapter.CreateContext(runCtx, slot, port)
				}, OnStatus: func(status client.Status) {
					bytes, _ := json.Marshal(status)
					var value map[string]any
					_ = json.Unmarshal(bytes, &value)
					value["type"] = "status"
					value["generation"] = message.Generation
					send(value)
				}})
				if runCtx.Err() == nil && err != nil {
					send(map[string]any{"type": "status", "state": "error", "mode": message.Mode, "error": err.Error(), "generation": message.Generation})
				}
			}(message)
		default:
			return errors.New("unknown control command")
		}
	}
	return scanner.Err()
}
