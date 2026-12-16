//go:build !linux || !amd64

package adapter

import (
	"chilllauncher/vpn/client"
	"context"
)

func HandleSetup() {}

func CreateContext(_ context.Context, slot byte, port uint16) (client.Device, error) {
	return Create(slot, port)
}
