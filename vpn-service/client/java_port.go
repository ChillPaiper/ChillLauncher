package client

import (
	"strconv"
	"strings"
)

// Linux /proc tables on amd64 contain address words in host order. Ignore
// loopback, unrelated processes and ambiguous matches, as on Windows.
func javaPort(sockets map[string]bool, tables ...string) uint16 {
	ports := map[uint16]bool{}
	for _, table := range tables {
		for _, row := range strings.Split(table, "\n") {
			fields := strings.Fields(row)
			if len(fields) < 10 || fields[3] != "0A" || !sockets[fields[9]] {
				continue
			}
			ip, hexPort, ok := strings.Cut(fields[1], ":")
			if !ok {
				continue
			}
			switch ip {
			case "00000000", "01000A0A", "00000000000000000000000000000000", "0000000000000000FFFF000001000A0A":
			default:
				continue
			}
			port, err := strconv.ParseUint(hexPort, 16, 16)
			if err == nil && port != 0 {
				ports[uint16(port)] = true
			}
		}
	}
	if ports[25565] {
		return 25565
	}
	if len(ports) == 1 {
		for port := range ports {
			return port
		}
	}
	return 0
}
