// Package winsystem builds commands with OS-resolved absolute paths.
// Elevated helpers must not search a caller-supplied PATH or PowerShell modules.
package winsystem

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"

	"golang.org/x/sys/windows"
)

func Command(ctx context.Context, name string, args ...string) (*exec.Cmd, error) {
	if name != "netsh.exe" && name != "WindowsPowerShell/v1.0/powershell.exe" {
		return nil, errors.New("unsupported adapter tool")
	}
	system, err := windows.GetSystemDirectory()
	if err != nil {
		return nil, err
	}
	root, err := windows.GetWindowsDirectory()
	if err != nil {
		return nil, err
	}
	if !filepath.IsAbs(system) || !filepath.IsAbs(root) {
		return nil, errors.New("missing system directory")
	}
	shell := filepath.Join(system, "WindowsPowerShell", "v1.0")
	cmd := exec.CommandContext(ctx, filepath.Join(system, name), args...)
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: windows.CREATE_NO_WINDOW}
	cmd.Dir = system
	for _, s := range os.Environ() {
		k, _, _ := strings.Cut(s, "=")
		switch strings.ToUpper(k) {
		case "SYSTEMROOT", "WINDIR", "COMSPEC", "PATH", "PSMODULEPATH", "PSMODULEANALYSISCACHEPATH":
			continue
		}
		cmd.Env = append(cmd.Env, s)
	}
	cmd.Env = append(cmd.Env, "SystemRoot="+root, "WINDIR="+root, "COMSPEC="+filepath.Join(system, "cmd.exe"),
		"PATH="+strings.Join([]string{system, root, filepath.Join(system, "Wbem"), shell}, ";"),
		"PSModulePath="+filepath.Join(shell, "Modules"))
	return cmd, nil
}
