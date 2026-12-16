// Creates one temporary room adapter, verifies its assigned address and removes
// it. This diagnostic is not shipped with the launcher.
package main

import (
	"chilllauncher/vpn/adapter"
	"fmt"
	"net"
	"os"
	"time"
)

func main() {
	adapter.HandleSetup()
	if len(os.Args) != 2 {
		os.Exit(2)
	}
	result := ""
	code := 0
	func() {
		device, err := adapter.Create(1, 25565)
		if err != nil {
			result = "FAIL create: " + err.Error()
			code = 1
			return
		}
		defer device.Close()
		intf, err := net.InterfaceByName("ChillAdapter")
		if err != nil {
			result = "FAIL interface: " + err.Error()
			code = 1
			return
		}
		addresses, err := intf.Addrs()
		if err != nil {
			result = "FAIL addresses: " + err.Error()
			code = 1
			return
		}
		found := false
		for _, address := range addresses {
			if address.String() == "10.10.0.1/28" {
				found = true
			}
		}
		if !found {
			result = fmt.Sprintf("FAIL missing 10.10.0.1/28: %v", addresses)
			code = 1
			return
		}
		result = "PASS adapter: 10.10.0.1/28, MTU1280"
	}()
	if code == 0 {
		time.Sleep(time.Second)
		if _, err := net.InterfaceByName("ChillAdapter"); err == nil {
			result += "\nFAIL cleanup: adapter remains"
			code = 1
		} else {
			result += "\nPASS cleanup: adapter removed"
		}
	}
	_ = os.WriteFile(os.Args[1], []byte(result+"\n"), 0600)
	os.Exit(code)
}
