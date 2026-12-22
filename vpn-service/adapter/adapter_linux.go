//go:build linux && amd64

package adapter

import (
	"context"
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"strconv"
	"time"

	"chilllauncher/vpn/client"
	"chilllauncher/vpn/protocol"
	"golang.org/x/sys/unix"
)

// Linux interface names are limited to 15 bytes. The managed server keeps
// its own persistent chillserver0, which a launcher never creates or opens.
const ServerAlias = "ChillServerTun"
const setupFlag = "--configure-room-tun"
const serverSetupFlag = "--configure-server-tun"

func deviceName(serverGuest bool) string {
	if serverGuest {
		return ServerAlias
	}
	return Alias
}

type tun struct{ *os.File }

func (d tun) Write(packet []byte) error {
	n, err := d.File.Write(packet)
	if err == nil && n != len(packet) {
		return errors.New("short TUN write")
	}
	return err
}

// This one-shot child is the only part that needs network administration rights.
// It receives a slot, never a command, file path, address or route from the caller.
// The private socket is inherited as stdin across pkexec. Passing the open
// descriptor lets the unprivileged Go client own the lifetime of the interface.
func HandleSetup() {
	if len(os.Args) < 2 || (os.Args[1] != setupFlag && os.Args[1] != serverSetupFlag) {
		return
	}
	if len(os.Args) != 3 || os.Geteuid() != 0 {
		os.Exit(1)
	}
	serverGuest := os.Args[1] == serverSetupFlag
	slot, err := strconv.Atoi(os.Args[2])
	if err != nil || !validSlot(slot, serverGuest) {
		os.Exit(1)
	}
	if kind, err := unix.GetsockoptInt(0, unix.SOL_SOCKET, unix.SO_TYPE); err != nil || kind != unix.SOCK_SEQPACKET {
		os.Exit(1)
	}
	if err := setup(byte(slot), serverGuest); err != nil {
		fmt.Fprint(os.Stderr, err)
		os.Exit(1)
	}
	os.Exit(0)
}

func setup(slot byte, serverGuest bool) error {
	name := deviceName(serverGuest)
	// A non-persistent, exclusive TUN cannot attach to or take over an existing device.
	fd, err := unix.Open("/dev/net/tun", unix.O_RDWR|unix.O_CLOEXEC|unix.O_NONBLOCK, 0)
	if err != nil {
		return err
	}
	defer unix.Close(fd)
	req, err := unix.NewIfreq(name)
	if err != nil {
		return err
	}
	req.SetUint16(unix.IFF_TUN | unix.IFF_NO_PI | unix.IFF_TUN_EXCL)
	if err := unix.IoctlIfreq(fd, unix.TUNSETIFF, req); err != nil {
		return err
	}

	ip := "/usr/sbin/ip"
	if _, err := os.Stat(ip); err != nil {
		ip = "/usr/bin/ip"
	}
	for _, args := range [][]string{
		{"address", "add", address(slot, serverGuest).String(), "dev", name},
		{"link", "set", "dev", name, "mtu", strconv.Itoa(protocol.MTU), "up"},
	} {
		cmd := exec.Command(ip, args...)
		cmd.Env = []string{"PATH=/usr/sbin:/usr/bin"}
		if err := cmd.Run(); err != nil {
			return err
		}
	}
	return unix.Sendmsg(0, []byte{slot}, unix.UnixRights(fd), nil, 0)
}

func Create(slot byte, port uint16) (client.Device, error) {
	return CreateContext(context.Background(), slot, port)
}

func CreateContext(parent context.Context, slot byte, port uint16) (client.Device, error) {
	if !protocol.ValidRoomPort(port, false) {
		return nil, errors.New("invalid room port")
	}
	return createAdapter(parent, slot, false)
}
func CreateServerGuestContext(parent context.Context, slot byte, port uint16) (client.Device, error) {
	if !protocol.ValidGamePort(port) {
		return nil, errors.New("invalid server port")
	}
	return createAdapter(parent, slot, true)
}
func createAdapter(parent context.Context, slot byte, serverGuest bool) (client.Device, error) {
	flag := setupFlag
	if serverGuest {
		flag = serverSetupFlag
	}
	if !validSlot(int(slot), serverGuest) {
		return nil, errors.New("invalid room slot")
	}
	if _, err := os.Stat("/dev/net/tun"); err != nil {
		return nil, errors.New("В системе недоступен TUN. Проверь /dev/net/tun.")
	}
	if _, err := os.Stat("/usr/bin/pkexec"); err != nil {
		return nil, errors.New("Для комнат в Linux установи pkexec и агент polkit.")
	}
	if _, err := os.Stat("/usr/sbin/ip"); err != nil {
		if _, err := os.Stat("/usr/bin/ip"); err != nil {
			return nil, errors.New("Для комнат в Linux установи iproute2.")
		}
	}
	addrs, err := net.InterfaceAddrs()
	if err != nil {
		return nil, err
	}
	pool := network(serverGuest)
	_, subnet, _ := net.ParseCIDR(pool.String())
	for _, addr := range addrs {
		if existing, ok := addr.(*net.IPNet); ok && (existing.Contains(subnet.IP) || subnet.Contains(existing.IP)) {
			return nil, fmt.Errorf("Сеть %s уже занята. Проверь другие VPN.", pool)
		}
	}
	pair, err := unix.Socketpair(unix.AF_UNIX, unix.SOCK_SEQPACKET|unix.SOCK_CLOEXEC, 0)
	if err != nil {
		return nil, err
	}
	defer unix.Close(pair[0])
	child := os.NewFile(uintptr(pair[1]), "setup")
	defer child.Close()
	ctx, cancel := context.WithTimeout(parent, 60*time.Second)
	defer cancel()
	// Refer to the running image rather than looking the executable up again on disk.
	cmd := exec.CommandContext(ctx, "/usr/bin/pkexec", "--disable-internal-agent",
		fmt.Sprintf("/proc/%d/exe", os.Getpid()), flag, strconv.Itoa(int(slot)))
	cmd.Stdin = child
	if err := cmd.Run(); err != nil {
		var exit *exec.ExitError
		if errors.As(err, &exit) && (exit.ExitCode() == 126 || exit.ExitCode() == 127) {
			return nil, errors.New("Нет разрешения на создание сети. Проверь агент polkit и повтори вход.")
		}
		return nil, errors.New("Не удалось создать виртуальную сеть. Проверь TUN и iproute2.")
	}
	// The child has exited. Never block if it failed to send its descriptor.
	var tag [1]byte
	control := make([]byte, unix.CmsgSpace(4))
	_, n, _, _, err := unix.Recvmsg(pair[0], tag[:], control, unix.MSG_CMSG_CLOEXEC|unix.MSG_DONTWAIT)
	if err != nil {
		return nil, err
	}
	messages, err := unix.ParseSocketControlMessage(control[:n])
	if err != nil || len(messages) != 1 {
		return nil, errors.New("missing TUN descriptor")
	}
	fds, err := unix.ParseUnixRights(&messages[0])
	if err != nil || len(fds) != 1 {
		return nil, errors.New("invalid TUN descriptor")
	}
	if tag[0] != slot || parent.Err() != nil {
		unix.Close(fds[0])
		return nil, errors.New("cancelled TUN setup")
	}
	return tun{os.NewFile(uintptr(fds[0]), deviceName(serverGuest))}, nil
}
