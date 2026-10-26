"""Tool locations shared by the Python release scripts (mirrors toolchain.ps1)."""
import os
import shutil
from pathlib import Path

TOOLS_ROOT = Path(os.environ.get('CHILL_TOOLS', r'D:\DlyaClode'))
VPS = 'root@185.236.24.82'
SSH_KEY = Path.home() / '.ssh' / 'chilllauncher_vps_ed25519'


def tool(name, *candidates):
    for candidate in candidates:
        if Path(candidate).is_file():
            return str(candidate)
    found = shutil.which(name)
    if not found:
        raise SystemExit(f'{name} not found; install it or set CHILL_TOOLS')
    return found


# Windows' built-in OpenSSH is too old for the VPS key exchange; prefer Git's.
SSH = tool('ssh', TOOLS_ROOT / 'Git/usr/bin/ssh.exe')
CURL = tool('curl', Path(os.environ.get('SystemRoot', r'C:\Windows')) / 'System32/curl.exe')


def ssh_command():
    return [SSH, '-i', str(SSH_KEY), '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes', VPS]
