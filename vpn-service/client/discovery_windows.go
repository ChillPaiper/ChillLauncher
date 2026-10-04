//go:build windows

package client

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"
)

func listeningJavaPort(parent context.Context) uint16 {
	ctx, cancel := context.WithTimeout(parent, 6*time.Second)
	defer cancel()
	script := "$ids=@(Get-Process java,javaw -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id); $ports=@(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Where-Object { $_.OwningProcess -in $ids -and $_.LocalAddress -in @('0.0.0.0','::','10.10.0.1') } | Select-Object -ExpandProperty LocalPort -Unique); if($ports -contains 25565){25565}elseif($ports.Count -eq 1){$ports[0]}"
	cmd := exec.CommandContext(ctx, filepath.Join(os.Getenv("SystemRoot"), "System32", "WindowsPowerShell", "v1.0", "powershell.exe"), "-NoProfile", "-NonInteractive", "-Command", script)
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: 0x08000000}
	data, err := cmd.Output()
	if err != nil || len(data) > 64 {
		return 0
	}
	port, _ := strconv.ParseUint(strings.TrimSpace(string(data)), 10, 16)
	return uint16(port)
}
