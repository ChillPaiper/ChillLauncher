"""Publish only the human-supplied Search Console verification file."""
from pathlib import Path
import hashlib
import subprocess
import shlex

ROOT = Path(__file__).resolve().parents[1]
NAME = 'google3d6c0f92114ea1a6.html'
source = ROOT / 'download-site-beta' / NAME
data = source.read_bytes()
assert data.strip() == ('google-site-verification: ' + NAME).encode()
assert len(data) < 1024
remote_code = '''
import hashlib, os, pathlib, re, sys
base = pathlib.Path('/var/www/chilllauncher-download/releases').resolve()
root = pathlib.Path('/var/www/chilllauncher-download/current').resolve(strict=True)
if root.parent != base or not re.fullmatch(r'[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}', root.name):
    raise SystemExit('Unexpected active site path')
name = 'google3d6c0f92114ea1a6.html'
data = sys.stdin.buffer.read(1025)
if len(data) > 1024 or data.strip() != ('google-site-verification: ' + name).encode():
    raise SystemExit('Unexpected verification file')
target = root / name
if target.exists() or target.is_symlink():
    if target.is_symlink() or target.read_bytes() != data:
        raise SystemExit('Existing verification file differs; refusing overwrite')
else:
    with target.open('xb') as stream: stream.write(data)
    os.chmod(target, 0o644)
print('Verification file published:', target)
print('SHA256:', hashlib.sha256(target.read_bytes()).hexdigest())
'''
ssh = ['C:/Program Files/OpenSSH/ssh.exe', '-i', str(Path.home()/'.ssh/chilllauncher_vps_ed25519'),
       '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes', 'root@185.236.24.82']
result = subprocess.run(ssh + ['python3 -c ' + shlex.quote(remote_code)], input=data, capture_output=True)
if result.returncode:
    raise SystemExit('Verification upload failed: ' + result.stderr.decode('utf-8', errors='replace'))
print(result.stdout.decode('utf-8'))
url = 'https://download.chillpaiper.ru/' + NAME
public = subprocess.run(['C:/Windows/System32/curl.exe', '--fail', '--silent', '--show-error',
    '--max-time', '30', url], capture_output=True)
assert public.returncode == 0 and public.stdout == data, 'Public verification file differs or is unavailable'
print('Public verification file matches:', url, hashlib.sha256(data).hexdigest())
