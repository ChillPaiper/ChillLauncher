//go:build linux

package client

import "testing"

func TestSelectableGateway(t *testing.T) {
	const routes = "tun0 00000000 00000000 0001 0 0 0 00000000\n" +
		"unused 00000000 0101A8C0 0003 0 0 0 00000000\n" +
		"eth0 00000000 0101A8C0 0003 0 0 200 00000000\n" +
		"bad 00000000 0101A8C0 0203 0 0 1 00000000\n" +
		"eth1 00000000 0101A8C0 0003 0 0 99 00000000\n"
	if gatewayDevice(routes, map[string]int{"eth0": 1, "eth1": 2, "tun0": 3, "bad": 4}) != 2 {
		t.Fatal("gateway selection")
	}
	if gatewayDevice(routes, nil) != 0 {
		t.Fatal("no eligible interfaces")
	}
}
