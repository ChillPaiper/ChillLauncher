//go:build (!windows && !linux) || !amd64

package adapter

import (
	"chilllauncher/vpn/client"
	"context"
	"errors"
)

func CreateServerGuestContext(_ context.Context, slot byte, port uint16) (client.Device, error) {
	return Create(slot, port)
}
func Create(slot byte, port uint16) (client.Device, error) {
	return nil, errors.New("ChillLauncher room adapter supports Windows and Linux x64")
}
