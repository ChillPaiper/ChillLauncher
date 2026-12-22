//go:build linux && amd64

package adapter

import (
	"chilllauncher/vpn/client"
	"chilllauncher/vpn/protocol"
	"errors"
	"golang.org/x/sys/unix"
	"net"
	"os"
)

// На Debian ограниченный systemd-модуль заранее создаёт этот TUN для пользователя службы.
// Процесс Java, контроллер и эта программа не получают CAP_NET_ADMIN или root.
func OpenServer(slot byte, port uint16) (client.Device, error) {
	if slot != 1 || !protocol.ValidGamePort(port) {
		return nil, errors.New("invalid server assignment")
	}
	const name = "chillserver0"
	iface, err := net.InterfaceByName(name)
	if err != nil || iface.MTU != protocol.MTU || iface.Flags&net.FlagUp == 0 {
		return nil, errors.New("Нужен активный chillserver0 с MTU 1280. Проверь chillserver-tun.service")
	}
	addrs, err := iface.Addrs()
	if err != nil {
		return nil, err
	}
	expected := address(1, true).String()
	ok := false
	for _, a := range addrs {
		if a.String() == expected {
			ok = true
		}
	}
	if !ok {
		return nil, errors.New("Неверный адрес chillserver0. Ожидается " + expected)
	}
	fd, err := unix.Open("/dev/net/tun", unix.O_RDWR|unix.O_CLOEXEC|unix.O_NONBLOCK, 0)
	if err != nil {
		return nil, err
	}
	dev, err := unix.NewIfreq(name)
	if err != nil {
		unix.Close(fd)
		return nil, err
	}
	dev.SetUint16(unix.IFF_TUN | unix.IFF_NO_PI)
	if err := unix.IoctlIfreq(fd, unix.TUNSETIFF, dev); err != nil {
		unix.Close(fd)
		return nil, err
	}
	return tun{os.NewFile(uintptr(fd), name)}, nil
}
