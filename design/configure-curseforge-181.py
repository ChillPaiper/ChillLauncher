"""Provision a user-supplied key over the existing pinned SSH connection.

The key is read from an ignored local file, sent only via stdin, and never
included in source, command arguments, logs, launcher assets or site archives.
"""
import argparse
from pathlib import Path
import subprocess
import urllib.request
import json

parser = argparse.ArgumentParser()
parser.add_argument('--key-file', type=Path, required=True)
args = parser.parse_args()
key = args.key_file.read_bytes().strip()
if not 20 <= len(key) <= 4096 or b'\n' in key or b'\r' in key:
    raise SystemExit('Invalid key file; value was not printed')
ssh = ['C:/Program Files/OpenSSH/ssh.exe', '-i', str(Path.home() / '.ssh/chilllauncher_vps_ed25519'),
       '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes', 'root@185.236.24.82']
# The current gateway reads this file per request, with no service restart.
command = '''set -eu
umask 077
test -d /var/lib/chilllauncher-drive
key_tmp=$(mktemp /var/lib/chilllauncher-drive/.curseforge-key.XXXXXX)
trap 'rm -f -- "$key_tmp"' EXIT
cat > "$key_tmp"
chmod 600 "$key_tmp"
user=$(systemctl show chilllauncher-mirror -p User --value)
chown "${user:-root}" "$key_tmp"
mv -f -- "$key_tmp" /var/lib/chilllauncher-drive/curseforge.key
stat -c 'CurseForge credential permissions: %a, owner: %U' /var/lib/chilllauncher-drive/curseforge.key
'''
result = subprocess.run(ssh + [command], input=key + b'\n', capture_output=True)
if result.returncode:
    raise SystemExit('SSH provisioning failed; key and remote output were not printed')
print(result.stdout.decode().strip())
request = urllib.request.Request('https://download.chillpaiper.ru/mirror/v1/curseforge/mods/search?classId=6&gameVersion=1.20.1&modLoaderType=1&searchFilter=JEI', headers={'User-Agent':'ChillLauncher/1.8.1'})
with urllib.request.urlopen(request, timeout=40) as response:
    data = json.load(response)
assert data['data'] and all(item['gameId'] == 432 for item in data['data'])
assert any('Just Enough Items' in item['name'] for item in data['data'])
print('Authenticated public Minecraft Forge catalog: passed')
