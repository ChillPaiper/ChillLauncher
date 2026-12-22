//go:build windows && amd64

package adapter

import (
	"chilllauncher/vpn/internal/winsystem"
	"context"
	"crypto/rand"
	"crypto/sha256"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync"

	"time"

	"chilllauncher/vpn/client"
	"chilllauncher/vpn/protocol"
	"golang.org/x/sys/windows"
	"golang.zx2c4.com/wintun"
)

const ServerAlias = "ChillServerAdapter"
const adapterGUID = "{52AD4CF2-5C84-4B61-A8C1-C19F87E63BD7}"
const serverAdapterGUID = "{5859F1F8-848A-4F0B-9A5B-2FB70ED398A6}"

func identity(serverGuest bool) (string, string) {
	if serverGuest {
		return ServerAlias, serverAdapterGUID
	}
	return Alias, adapterGUID
}

// Keep a named kernel object alive for the lifetime of this adapter only.
// The handle, not thread ownership, is the lease, so Close can run on any goroutine.
func reserveAdapter(name, guid string) (windows.Handle, error) {
	key, err := windows.UTF16PtrFromString("Global\\ChillLauncher.Adapter." + guid)
	if err != nil {
		return 0, err
	}
	lease, err := windows.CreateMutex(nil, false, key)
	if err != nil {
		if lease != 0 {
			_ = windows.CloseHandle(lease)
		}
		if errors.Is(err, windows.ERROR_ALREADY_EXISTS) {
			return 0, fmt.Errorf("Адаптер %s уже используется", name)
		}
		return 0, err
	}
	return lease, nil
}

//go:embed wintun.dll
var driver []byte

//go:embed WINTUN-LICENSE.txt
var driverLicense []byte

type Device struct {
	mu        sync.RWMutex
	adapter   *wintun.Adapter
	session   wintun.Session
	lock      *os.File
	lease     windows.Handle
	rules     string
	closed    bool
	started   bool
	rulesMu   sync.Mutex
	dynamic   bool
	worldPort uint16
}

// Two helpers may start together. Publish a complete DLL without replacing a
// file a concurrent helper created. Both readers still verify the locked file.
func installDriver(destination string) error {
	file, err := os.CreateTemp(filepath.Dir(destination), ".wintun-*.tmp")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	if _, err = file.Write(driver); err == nil {
		err = file.Sync()
	}
	closeErr := file.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	from, err := windows.UTF16PtrFromString(file.Name())
	if err != nil {
		return err
	}
	to, err := windows.UTF16PtrFromString(destination)
	if err != nil {
		return err
	}
	err = windows.MoveFile(from, to)
	if errors.Is(err, os.ErrExist) {
		return nil
	}
	return err
}

func ensureDriver() (*os.File, error) {
	exe, e := os.Executable()
	if e != nil {
		return nil, e
	}
	destination := filepath.Join(filepath.Dir(exe), "wintun.dll")
	if file, e := os.OpenFile(filepath.Join(filepath.Dir(exe), "Wintun-LICENSE.txt"), os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600); e == nil {
		_, _ = file.Write(driverLicense)
		_ = file.Close()
	}
	if _, e := os.Lstat(destination); errors.Is(e, os.ErrNotExist) {
		if e := installDriver(destination); e != nil {
			return nil, e
		}
	}
	if info, e := os.Lstat(destination); e != nil || !info.Mode().IsRegular() {
		return nil, errors.New("Wintun path must be an ordinary file")
	}
	path, e := windows.UTF16PtrFromString(destination)
	if e != nil {
		return nil, e
	}
	handle, e := windows.CreateFile(path, windows.GENERIC_READ, windows.FILE_SHARE_READ, nil, windows.OPEN_EXISTING, windows.FILE_FLAG_OPEN_REPARSE_POINT, 0)
	if e != nil {
		return nil, e
	}
	var info windows.ByHandleFileInformation
	if err := windows.GetFileInformationByHandle(handle, &info); err != nil || info.FileAttributes&(windows.FILE_ATTRIBUTE_REPARSE_POINT|windows.FILE_ATTRIBUTE_DIRECTORY) != 0 || info.NumberOfLinks != 1 || info.FileSizeHigh != 0 || int(info.FileSizeLow) != len(driver) {
		windows.CloseHandle(handle)
		return nil, errors.New("invalid Wintun driver file")
	}
	file := os.NewFile(uintptr(handle), destination)
	hash := sha256.New()
	if _, e = io.Copy(hash, file); e != nil {
		file.Close()
		return nil, e
	}
	expected := sha256.Sum256(driver)
	if string(hash.Sum(nil)) != string(expected[:]) {
		file.Close()
		return nil, errors.New("Wintun checksum does not match the embedded signed driver")
	}
	return file, nil
}
func command(name string, args ...string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	cmd, e := winsystem.Command(ctx, name, args...)
	if e != nil {
		return e
	}
	output, e := cmd.CombinedOutput()
	if e != nil {
		if len(output) > 4096 {
			output = output[:4096]
		}
		return fmt.Errorf("adapter setup: %w: %s", e, output)
	}
	return nil
}
func checkConflict(ownAllowed bool, name string, pool netip.Prefix) error {
	interfaces, e := net.Interfaces()
	if e != nil {
		return e
	}
	for _, intf := range interfaces {
		if strings.EqualFold(intf.Name, name) {
			if ownAllowed {
				continue
			}
			return fmt.Errorf("Адаптер %s уже используется", name)
		}
		addresses, _ := intf.Addrs()
		for _, address := range addresses {
			prefix, e := netip.ParsePrefix(address.String())
			if e == nil && prefix.Overlaps(pool) {
				return fmt.Errorf("Подсеть %s уже занята", pool)
			}
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	cmd, e := winsystem.Command(ctx, "WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command", "ConvertTo-Json -InputObject @(Get-NetRoute -AddressFamily IPv4 | Select-Object DestinationPrefix,InterfaceAlias) -Compress")
	if e != nil {
		return e
	}
	data, e := cmd.Output()
	if e != nil || len(data) > 256<<10 {
		return errors.New("could not inspect IPv4 routes")
	}
	var routes []struct{ DestinationPrefix, InterfaceAlias string }
	if json.Unmarshal(data, &routes) != nil {
		return errors.New("invalid IPv4 route inventory")
	}
	for _, route := range routes {
		if ownAllowed && strings.EqualFold(route.InterfaceAlias, name) {
			continue
		}
		prefix, e := netip.ParsePrefix(route.DestinationPrefix)
		if e == nil && prefix.Bits() != 0 && prefix.Overlaps(pool) {
			return fmt.Errorf("Сеть комнаты %s перехватывает %s. Добавь её в исключения этого VPN или отключи его перед подключением", pool, route.InterfaceAlias)
		}
	}
	return nil
}

// A crash can leave persistent firewall rules. The per-adapter lease is
// exclusive; remove only known generated names for the ordinary room adapter.
func clearRoomRules() error {
	return command("WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
		"$ErrorActionPreference='Stop'; Get-NetFirewallRule -DisplayName 'ChillLauncherRoom-*','ChillLauncher Minecraft room' -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -cmatch '^ChillLauncherRoom-[A-Za-z2-7]{26}-(Minecraft|Ping)$' -or ($_.Name -cmatch '^ChillLauncherRoom-[A-Za-z2-7]{26}-Java-([0-9A-F]{16}|World)$' -and $_.DisplayName -eq 'ChillLauncher Minecraft room') } | Remove-NetFirewallRule")
}

// SetWorldPort permits only the Java process listening on the announced
// Minecraft port. Revoke the previous rule when a world is closed or changed.
func (d *Device) SetWorldPort(port uint16) error {
	d.rulesMu.Lock()
	defer d.rulesMu.Unlock()
	if !d.dynamic || !protocol.ValidRoomPort(port, false) {
		return errors.New("invalid room port")
	}
	if d.worldPort == port {
		return nil
	}
	script := "$ErrorActionPreference='Stop'; $name='" + d.rules + "-Java-World'; Get-NetFirewallRule -Name $name -ErrorAction SilentlyContinue | Remove-NetFirewallRule; "
	d.worldPort = 0
	if port != 0 {
		script += fmt.Sprintf("$port=%d; ", port) +
			"$ids=@(Get-NetTCPConnection -State Listen -LocalPort $port -ErrorAction SilentlyContinue | Where-Object { $_.LocalAddress -in @('0.0.0.0','::','10.10.0.1') } | Select-Object -ExpandProperty OwningProcess -Unique); " +
			"$apps=@(Get-Process java,javaw -ErrorAction SilentlyContinue | Where-Object { $_.Id -in $ids -and $_.Path } | Select-Object -ExpandProperty Path -Unique); " +
			"if($apps.Count -ne 1){throw 'Minecraft listener not ready'}; " +
			"New-NetFirewallRule -Name $name -DisplayName 'ChillLauncher Minecraft room' -Group '" + d.rules + "' -Direction Inbound -Action Allow -Protocol TCP -Program $apps[0] -LocalPort $port -InterfaceAlias 'ChillAdapter' -LocalAddress 10.10.0.1 -RemoteAddress 10.10.0.0/28 -Profile Any | Out-Null"
	}
	if err := command("WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script); err != nil {
		return err
	}
	d.worldPort = port
	return nil
}

func Create(slot byte, port uint16) (client.Device, error) {
	return createAdapter(slot, port, false)
}
func CreateServerGuestContext(_ context.Context, slot byte, port uint16) (client.Device, error) {
	return createAdapter(slot, port, true)
}
func createAdapter(slot byte, port uint16, serverGuest bool) (client.Device, error) {
	if !validSlot(int(slot), serverGuest) || !protocol.ValidRoomPort(port, serverGuest) {
		return nil, errors.New("invalid room address")
	}
	name, id := identity(serverGuest)
	subnet := network(serverGuest)
	mask := net.IP(net.CIDRMask(subnet.Bits(), 32)).String()
	guid, e := windows.GUIDFromString(id)
	if e != nil {
		return nil, e
	}
	lease, e := reserveAdapter(name, id)
	if e != nil {
		return nil, e
	}
	device := &Device{lease: lease}
	success := false
	defer func() {
		if !success {
			device.Close()
		}
	}()
	if e = checkConflict(false, name, subnet); e != nil {
		return nil, e
	}
	if device.lock, e = ensureDriver(); e != nil {
		return nil, e
	}
	// A stable GUID identifies only our adapter, even if Windows assigns a
	// different connection alias while recreating it.
	device.adapter, e = wintun.CreateAdapter(name, name, &guid)
	if e != nil {
		return nil, fmt.Errorf("create adapter (administrator rights required): %w", e)
	}
	device.session, e = device.adapter.StartSession(1 << 20)
	if e != nil {
		return nil, e
	}
	device.started = true
	if e = command("WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
		"$ErrorActionPreference='Stop'; $a=Get-NetAdapter -IncludeHidden | Where-Object { $_.InterfaceGuid -eq '"+id+"' }; if(@($a).Count -ne 1){throw '"+name+" was not found'}; if($a.Name -ne '"+name+"'){$a | Rename-NetAdapter -NewName '"+name+"' -Confirm:$false}; if((Get-NetAdapter -IncludeHidden | Where-Object { $_.InterfaceGuid -eq '"+id+"' }).Name -ne '"+name+"'){throw '"+name+" alias was not applied'}"); e != nil {
		return nil, e
	}
	// Every address is assigned by the coordinator on an isolated TUN. There
	// is no shared Ethernet segment to probe. Disabling DAD here also ensures
	// Minecraft can bind immediately, rather than seeing a tentative address.
	if e = command("netsh.exe", "interface", "ipv4", "set", "interface", name, "dadtransmits=0", "store=active"); e != nil {
		return nil, e
	}
	if e = command("netsh.exe", "interface", "ipv4", "set", "address", "name="+name, "source=static", "address="+address(slot, serverGuest).Addr().String(), "mask="+mask, "gateway=none", "store=active"); e != nil {
		return nil, e
	}
	if e = command("netsh.exe", "interface", "ipv4", "set", "subinterface", name, fmt.Sprintf("mtu=%d", protocol.MTU), "store=active"); e != nil {
		return nil, e
	}
	// Server guests initiate TCP connections. No inbound firewall changes.
	if !serverGuest {
		if e = device.configureRoomRules(slot, port); e != nil {
			return nil, e
		}
	}
	// Some VPN apps copy newly created routes after the adapter appears.
	// Verify again after setup, preserving every route owned by other software.
	if e = checkConflict(true, name, subnet); e != nil {
		return nil, e
	}
	success = true
	return device, nil
}

func (device *Device) configureRoomRules(slot byte, port uint16) error {
	// Never remove another process's rules, even across a fast reconnect.
	if !protocol.ValidRoomPort(port, false) {
		return errors.New("invalid game port")
	}
	if err := clearRoomRules(); err != nil {
		return err
	}
	device.rules = "ChillLauncherRoom-" + rand.Text()
	if slot == 1 && port != 0 {
		mcRule := device.rules + "-Minecraft"
		mcScript := fmt.Sprintf("$ErrorActionPreference='Stop'; New-NetFirewallRule -Name '%s' -DisplayName '%s' -Direction Inbound -Action Allow -Protocol TCP -LocalPort %d -InterfaceAlias 'ChillAdapter' -LocalAddress 10.10.0.1 -RemoteAddress 10.10.0.0/28 -Profile Any | Out-Null", mcRule, mcRule, port)
		if e := command("WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command", mcScript); e != nil {
			return e
		}
	}
	device.dynamic = slot == 1 && port == 0
	pingRule := device.rules + "-Ping"
	pingScript := fmt.Sprintf("$ErrorActionPreference='Stop'; New-NetFirewallRule -Name '%s' -DisplayName '%s' -Direction Inbound -Action Allow -Protocol ICMPv4 -IcmpType 8 -InterfaceAlias 'ChillAdapter' -LocalAddress 10.10.0.%d -RemoteAddress 10.10.0.0/28 -Profile Any | Out-Null", pingRule, pingRule, slot)
	return command("WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command", pingScript)
}
func (d *Device) Read(buffer []byte) (int, error) {
	for {
		// Wintun has separate send/receive rings. Waiting for an outbound
		// packet must not block delivery of an inbound packet into Windows.
		// A shared lifecycle lock keeps the session alive during this wait;
		// Close alone takes the exclusive lock before ending the session.
		d.mu.RLock()
		if d.closed {
			d.mu.RUnlock()
			return 0, io.EOF
		}
		packet, e := d.session.ReceivePacket()
		if e == nil {
			n := copy(buffer, packet)
			d.session.ReleaseReceivePacket(packet)
			d.mu.RUnlock()
			return n, nil
		}
		event := d.session.ReadWaitEvent()
		if !errors.Is(e, windows.ERROR_NO_MORE_ITEMS) {
			d.mu.RUnlock()
			return 0, e
		}
		_, e = windows.WaitForSingleObject(event, 100)
		d.mu.RUnlock()
		if e != nil {
			return 0, e
		}
	}
}
func (d *Device) Write(packet []byte) error {
	d.mu.RLock()
	defer d.mu.RUnlock()
	if d.closed {
		return io.EOF
	}
	if len(packet) == 0 || len(packet) > protocol.MTU {
		return errors.New("invalid adapter packet size")
	}
	next, e := d.session.AllocateSendPacket(len(packet))
	if e != nil {
		return e
	}
	copy(next, packet)
	d.session.SendPacket(next)
	return nil
}
func (d *Device) Close() error {
	d.mu.Lock()
	if d.closed {
		d.mu.Unlock()
		return nil
	}
	d.closed = true

	if d.started {
		d.session.End()
	}
	if d.adapter != nil {
		d.adapter.Close()
	}
	if d.lock != nil {
		d.lock.Close()
	}
	d.mu.Unlock()
	d.rulesMu.Lock()
	defer d.rulesMu.Unlock()
	if d.dynamic {
		d.dynamic = false
		_ = command("WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command", "Get-NetFirewallRule -Group '"+d.rules+"' -ErrorAction SilentlyContinue | Remove-NetFirewallRule -ErrorAction SilentlyContinue")
	}
	if d.rules != "" {
		_ = command("netsh.exe", "advfirewall", "firewall", "delete", "rule", "name="+d.rules+"-Minecraft")
		_ = command("netsh.exe", "advfirewall", "firewall", "delete", "rule", "name="+d.rules+"-Ping")
	}
	if d.lease != 0 {
		_ = windows.CloseHandle(d.lease)
	}
	return nil
}
