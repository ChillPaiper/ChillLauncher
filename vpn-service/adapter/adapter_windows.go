//go:build windows && amd64

package adapter

import (
	"context"
	"crypto/sha256"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"sync"
	"syscall"
	"time"

	"chilllauncher/vpn/client"
	"chilllauncher/vpn/protocol"
	"golang.org/x/sys/windows"
	"golang.zx2c4.com/wintun"
)

const Alias = "ChillAdapter"
const adapterGUID = "{52AD4CF2-5C84-4B61-A8C1-C19F87E63BD7}"

//go:embed wintun.dll
var driver []byte

//go:embed WINTUN-LICENSE.txt
var driverLicense []byte

type Device struct {
	mu       sync.RWMutex
	adapter  *wintun.Adapter
	session  wintun.Session
	lock     *os.File
	closed   bool
	started  bool
	closing  chan struct{}
	javaDone chan struct{}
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
	if info, e := os.Lstat(destination); errors.Is(e, os.ErrNotExist) {
		file, e := os.OpenFile(destination, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
		if e != nil {
			return nil, e
		}
		_, e = file.Write(driver)
		if e == nil {
			e = file.Sync()
		}
		closeErr := file.Close()
		if e == nil {
			e = closeErr
		}
		if e != nil {
			return nil, e
		}
	} else if e != nil || !info.Mode().IsRegular() {
		return nil, errors.New("Wintun path must be an ordinary file")
	}
	path, e := windows.UTF16PtrFromString(destination)
	if e != nil {
		return nil, e
	}
	handle, e := windows.CreateFile(path, windows.GENERIC_READ, windows.FILE_SHARE_READ, nil, windows.OPEN_EXISTING, windows.FILE_ATTRIBUTE_NORMAL, 0)
	if e != nil {
		return nil, e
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
	cmd := exec.CommandContext(ctx, filepath.Join(os.Getenv("SystemRoot"), "System32", name), args...)
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: 0x08000000}
	output, e := cmd.CombinedOutput()
	if e != nil {
		if len(output) > 4096 {
			output = output[:4096]
		}
		return fmt.Errorf("adapter setup: %w: %s", e, output)
	}
	return nil
}
func checkConflict(ownAllowed bool) error {
	pool := netip.MustParsePrefix("10.10.0.0/28")
	interfaces, e := net.Interfaces()
	if e != nil {
		return e
	}
	for _, intf := range interfaces {
		if intf.Name == Alias {
			if ownAllowed {
				continue
			}
			return errors.New("another ChillLauncher room adapter is active")
		}
		addresses, _ := intf.Addrs()
		for _, address := range addresses {
			prefix, e := netip.ParsePrefix(address.String())
			if e == nil && prefix.Addr().Is4() && (prefix.Contains(pool.Addr()) || pool.Contains(prefix.Addr())) {
				return errors.New("10.10.0.0/28 conflicts with an existing network")
			}
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, filepath.Join(os.Getenv("SystemRoot"), "System32", "WindowsPowerShell", "v1.0", "powershell.exe"), "-NoProfile", "-NonInteractive", "-Command", "@(Get-NetRoute -AddressFamily IPv4 | Select-Object DestinationPrefix,InterfaceAlias) | ConvertTo-Json -Compress")
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: 0x08000000}
	data, e := cmd.Output()
	if e != nil || len(data) > 256<<10 {
		return errors.New("could not inspect IPv4 routes")
	}
	var routes []struct{ DestinationPrefix, InterfaceAlias string }
	if json.Unmarshal(data, &routes) != nil {
		return errors.New("invalid IPv4 route inventory")
	}
	for _, route := range routes {
		if ownAllowed && route.InterfaceAlias == Alias {
			continue
		}
		prefix, e := netip.ParsePrefix(route.DestinationPrefix)
		if e == nil && prefix.Bits() != 0 && (prefix.Contains(pool.Addr()) || pool.Contains(prefix.Addr())) {
			return fmt.Errorf("Сеть комнаты 10.10.0.0/28 перехватывает %s. Добавь её в исключения этого VPN или отключи его перед подключением", route.InterfaceAlias)
		}
	}
	return nil
}
func roomJavaRules() error {
	return command("WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
		"$ErrorActionPreference='Stop'; $paths=@(Get-Process java,javaw -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Path -Unique); foreach($path in $paths){ if(!$path){continue}; $hash=[BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($path))).Replace('-','').Substring(0,16); $name='ChillLauncherRoomJava-'+$hash; if(!(Get-NetFirewallRule -Name $name -ErrorAction SilentlyContinue)){ New-NetFirewallRule -Name $name -DisplayName 'ChillLauncher Minecraft room' -Group 'ChillLauncherRoomJava' -Direction Inbound -Action Allow -Protocol TCP -Program $path -LocalAddress 10.10.0.1 -RemoteAddress 10.10.0.0/28 -Profile Any | Out-Null } }")
}

func Create(slot byte, port uint16) (client.Device, error) {
	if slot < 1 || slot > protocol.Participants {
		return nil, errors.New("invalid room address")
	}
	if e := checkConflict(false); e != nil {
		return nil, e
	}
	lock, e := ensureDriver()
	if e != nil {
		return nil, e
	}
	// A stable GUID identifies only our adapter, even if Windows assigns a
	// different connection alias while recreating it.
	guid, e := windows.GUIDFromString(adapterGUID)
	if e != nil {
		lock.Close()
		return nil, e
	}
	adapter, e := wintun.CreateAdapter(Alias, Alias, &guid)
	if e != nil {
		lock.Close()
		return nil, fmt.Errorf("create adapter (administrator rights required): %w", e)
	}
	device := &Device{adapter: adapter, lock: lock, closing: make(chan struct{})}
	success := false
	defer func() {
		if !success {
			device.Close()
		}
	}()
	device.session, e = adapter.StartSession(1 << 20)
	if e != nil {
		return nil, e
	}
	device.started = true
	if e = command("WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
		"$ErrorActionPreference='Stop'; $a=Get-NetAdapter -IncludeHidden | Where-Object { $_.InterfaceGuid -eq '"+adapterGUID+"' }; if(@($a).Count -ne 1){throw 'ChillAdapter was not found'}; if($a.Name -ne '"+Alias+"'){$a | Rename-NetAdapter -NewName '"+Alias+"' -Confirm:$false}; if((Get-NetAdapter -IncludeHidden | Where-Object { $_.InterfaceGuid -eq '"+adapterGUID+"' }).Name -ne '"+Alias+"'){throw 'ChillAdapter alias was not applied'}"); e != nil {
		return nil, e
	}
	// Every address is assigned by the coordinator on an isolated TUN. There
	// is no shared Ethernet segment to probe. Disabling DAD here also ensures
	// Minecraft can bind immediately, rather than seeing a tentative address.
	if e = command("netsh.exe", "interface", "ipv4", "set", "interface", Alias, "dadtransmits=0", "store=active"); e != nil {
		return nil, e
	}
	if e = command("netsh.exe", "interface", "ipv4", "set", "address", "name="+Alias, "source=static", fmt.Sprintf("address=10.10.0.%d", slot), "mask=255.255.255.240", "gateway=none", "store=active"); e != nil {
		return nil, e
	}
	if e = command("netsh.exe", "interface", "ipv4", "set", "subinterface", Alias, fmt.Sprintf("mtu=%d", protocol.MTU), "store=active"); e != nil {
		return nil, e
	}
	// Rules are restricted to this adapter and room subnet, never 'allow all'.
	_ = command("netsh.exe", "advfirewall", "firewall", "delete", "rule", "name=ChillLauncherRoomMinecraft")
	_ = command("netsh.exe", "advfirewall", "firewall", "delete", "rule", "name=ChillLauncherRoomPing")
	if slot == 1 && port != 0 {
		if e = command("netsh.exe", "advfirewall", "firewall", "add", "rule", "name=ChillLauncherRoomMinecraft", "dir=in", "action=allow", "protocol=TCP", fmt.Sprintf("localport=%d", port), "localip=10.10.0.1", "remoteip=10.10.0.0/28", "profile=any", "enable=yes"); e != nil {
			return nil, e
		}
	}
	if slot == 1 && port == 0 {
		// Only Java programs receive inbound TCP on our isolated room address.
		// Refresh while the room is active so a game started later also works.
		if e = roomJavaRules(); e != nil {
			return nil, e
		}
		device.javaDone = make(chan struct{})
		go func() {
			defer close(device.javaDone)
			ticker := time.NewTicker(8 * time.Second)
			defer ticker.Stop()
			for {
				select {
				case <-device.closing:
					return
				case <-ticker.C:
					_ = roomJavaRules()
				}
			}
		}()
	}
	if e = command("netsh.exe", "advfirewall", "firewall", "add", "rule", "name=ChillLauncherRoomPing", "dir=in", "action=allow", "protocol=icmpv4:8,any", fmt.Sprintf("localip=10.10.0.%d", slot), "remoteip=10.10.0.0/28", "profile=any", "enable=yes"); e != nil {
		return nil, e
	}
	// Some VPN apps copy newly created routes after the adapter appears.
	// Verify again after setup, preserving every route owned by other software.
	if e = checkConflict(true); e != nil {
		return nil, e
	}
	success = true
	return device, nil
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
	close(d.closing)
	if d.started {
		d.session.End()
	}
	d.adapter.Close()
	d.lock.Close()
	d.mu.Unlock()
	if d.javaDone != nil {
		<-d.javaDone
	}
	_ = command("WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive", "-Command", "Get-NetFirewallRule -Group 'ChillLauncherRoomJava' -ErrorAction SilentlyContinue | Remove-NetFirewallRule -ErrorAction SilentlyContinue")
	_ = command("netsh.exe", "advfirewall", "firewall", "delete", "rule", "name=ChillLauncherRoomMinecraft")
	_ = command("netsh.exe", "advfirewall", "firewall", "delete", "rule", "name=ChillLauncherRoomPing")
	return nil
}
