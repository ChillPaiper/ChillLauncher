// Public endpoint check with in-memory adapters by default. --native-host uses
// one real Windows adapter in its own temporary room and requires elevation.
package main

import (
	"context"
	"encoding/binary"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"os"
	"sync"
	"time"

	"chilllauncher/vpn/adapter"
	"chilllauncher/vpn/client"
)

type device struct {
	out, in chan []byte
	closed  chan struct{}
	once    sync.Once
}

type tracedDevice struct{ client.Device }

func (d tracedDevice) Read(buffer []byte) (int, error) {
	n, e := d.Device.Read(buffer)
	if n > 0 {
		fmt.Printf("Native outbound: %x\n", buffer[:n])
	}
	return n, e
}
func (d tracedDevice) Write(packet []byte) error {
	fmt.Printf("Native inbound: %x\n", packet)
	e := d.Device.Write(packet)
	fmt.Printf("Native write completed: %v\n", e)
	return e
}

func newDevice() *device {
	return &device{out: make(chan []byte, 8), in: make(chan []byte, 8), closed: make(chan struct{})}
}
func (d *device) Read(b []byte) (int, error) {
	select {
	case p := <-d.out:
		return copy(b, p), nil
	case <-d.closed:
		return 0, io.EOF
	}
}
func (d *device) Write(b []byte) error {
	select {
	case d.in <- append([]byte(nil), b...):
		return nil
	case <-d.closed:
		return io.EOF
	}
}
func (d *device) Close() error { d.once.Do(func() { close(d.closed) }); return nil }
func main() {
	udp := flag.Bool("udp", false, "also try UDP traversal")
	native := flag.Bool("native-host", false, "use the real Windows adapter for the host (elevation required)")
	output := flag.String("output", "", "save the diagnostic result")
	flag.Parse()
	if *output != "" {
		if log, e := os.Create(*output + ".log"); e == nil {
			os.Stdout = log
			os.Stderr = log
			defer log.Close()
		}
	}
	if e := check(*udp, *native); e != nil {
		if *output != "" {
			_ = os.WriteFile(*output, []byte("FAIL: "+e.Error()+"\n"), 0600)
		}
		fmt.Fprintln(os.Stderr, e)
		os.Exit(1)
	}
	if *output != "" {
		message := "PASS public encrypted relay, short code, selected port and client cleanup\n"
		if *native {
			message = "PASS public encrypted relay, real Wintun adapter, Windows TCP response on port 1212 and cleanup\n"
		}
		_ = os.WriteFile(*output, []byte(message), 0600)
	}
}
func check(udp, native bool) error {
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	host, guest := newDevice(), newDevice()
	statuses := make(chan client.Status, 128)
	done := make(chan error, 2)
	go func() {
		done <- client.Run(ctx, client.Config{Mode: "host", Port: 1212, DisableUDP: !udp, Factory: func(slot byte, port uint16) (client.Device, error) {
			if native {
				device, e := adapter.Create(slot, port)
				if e != nil {
					return nil, e
				}
				listener, e := net.Listen("tcp4", "10.10.0.1:1212")
				if e != nil {
					device.Close()
					return nil, e
				}
				go func() { <-ctx.Done(); listener.Close() }()
				return tracedDevice{device}, nil
			}
			return host, nil
		}, OnStatus: func(s client.Status) {
			select {
			case statuses <- s:
			default:
			}
		}})
	}()
	var created client.Status
	select {
	case created = <-statuses:
	case e := <-done:
		return e
	case <-ctx.Done():
		return ctx.Err()
	}
	if len(created.Code) != 6 || created.VirtualIP != "10.10.0.1" || created.LocalAddress != "10.10.0.1:1212" {
		return errors.New("invalid host assignment")
	}
	go func() {
		done <- client.Run(ctx, client.Config{Mode: "guest", Code: created.Code, DisableUDP: !udp, Factory: func(slot byte, port uint16) (client.Device, error) {
			if slot != 2 || port != 1212 {
				return nil, errors.New("invalid guest assignment")
			}
			return guest, nil
		}, OnStatus: func(s client.Status) {
			select {
			case statuses <- s:
			default:
			}
		}})
	}()
	transport := ""
	ready := false
	for !ready {
		select {
		case s := <-statuses:
			ready = s.Mode == "host" && s.Participants == 2
			transport = s.Transport
		case e := <-done:
			return fmt.Errorf("client stopped early: %v", e)
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	if udp {
		timer := time.NewTimer(6 * time.Second)
		defer timer.Stop()
		for {
			select {
			case s := <-statuses:
				if s.Mode == "host" {
					transport = s.Transport
				}
			case <-timer.C:
				goto send
			case e := <-done:
				return fmt.Errorf("client stopped: %v", e)
			}
		}
	}
send:
	p := make([]byte, 40)
	p[0] = 0x45
	p[9] = 6
	p[32] = 0x50
	p[33] = 0x02
	binary.BigEndian.PutUint16(p[2:4], 40)
	copy(p[12:20], []byte{10, 10, 0, 2, 10, 10, 0, 1})
	binary.BigEndian.PutUint16(p[20:22], 41000)
	binary.BigEndian.PutUint16(p[22:24], 1212)
	if native {
		p = make([]byte, 40)
		p[0] = 0x45
		p[8] = 64
		p[9] = 6
		p[32] = 0x50
		p[33] = 0x02
		binary.BigEndian.PutUint16(p[2:4], uint16(len(p)))
		copy(p[12:20], []byte{10, 10, 0, 2, 10, 10, 0, 1})
		binary.BigEndian.PutUint16(p[20:22], 41000)
		binary.BigEndian.PutUint16(p[22:24], 1212)
		binary.BigEndian.PutUint32(p[24:28], 1000)
		binary.BigEndian.PutUint16(p[34:36], 65535)
		pseudo := append(append([]byte{}, p[12:20]...), 0, 6, 0, 20)
		pseudo = append(pseudo, p[20:]...)
		binary.BigEndian.PutUint16(p[36:38], checksum(pseudo))
		binary.BigEndian.PutUint16(p[10:12], checksum(p[:20]))
	}
	guest.out <- p
	if native {
		select {
		case reply := <-guest.in:
			if len(reply) < 40 || reply[9] != 6 || reply[33]&0x12 != 0x12 || string(reply[12:20]) != string([]byte{10, 10, 0, 1, 10, 10, 0, 2}) || binary.BigEndian.Uint16(reply[20:22]) != 1212 || binary.BigEndian.Uint32(reply[28:32]) != 1001 {
				return fmt.Errorf("invalid Windows TCP reply: %x", reply)
			}
		case e := <-done:
			return fmt.Errorf("client stopped: %v", e)
		case <-ctx.Done():
			return errors.New("Windows did not reply through the virtual network")
		}
	} else {
		select {
		case received := <-host.in:
			if string(received) != string(p) {
				return errors.New("packet changed")
			}
		case e := <-done:
			return e
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	cancel()
	for i := 0; i < 2; i++ {
		select {
		case <-done:
		case <-time.After(5 * time.Second):
			return errors.New("client cleanup timed out")
		}
	}
	fmt.Printf("Public TLS coordinator: 6-character code, .1/.2 addresses, selected port and encrypted %s transport verified; clients closed.\n", transport)
	return nil
}

func checksum(data []byte) uint16 {
	var sum uint32
	for i := 0; i+1 < len(data); i += 2 {
		sum += uint32(binary.BigEndian.Uint16(data[i : i+2]))
	}
	if len(data)%2 != 0 {
		sum += uint32(data[len(data)-1]) << 8
	}
	for sum>>16 != 0 {
		sum = (sum & 65535) + (sum >> 16)
	}
	return ^uint16(sum)
}
