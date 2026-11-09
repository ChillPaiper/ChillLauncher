"""Publish the updater files for 1.9.4 on the VPS and verify them through the public domain.

There is no download site any more: download.chillpaiper.ru serves only what installed launchers use,
the update manifest (/launcher/latest.json), the setup it points to and the mirror (/mirror/v1/*).
Each release gets its own snapshot folder; `current` switches atomically and only the previous
snapshot is kept for a rollback. Run after verify-release-194.py.
"""
import hashlib
import json
import subprocess
import sys
import time
from pathlib import Path
from urllib.request import Request, urlopen

sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolchain import ssh_command  # noqa: E402

VERSION = '1.9.4'
root = Path(__file__).resolve().parents[1]
setup = root / f'release-{VERSION}' / f'ChillLauncher-Setup-{VERSION}.exe'
manifest_path = root / 'download-site-beta/launcher/latest.json'
manifest = json.loads(manifest_path.read_bytes())
setup_bytes = setup.read_bytes()
digest = hashlib.sha256(setup_bytes).hexdigest()
assert manifest['version'] == VERSION, 'Manifest is for another version'
assert manifest['url'].startswith(f'https://download.chillpaiper.ru/release-{VERSION}/{setup.name}?'), 'Manifest URL'
assert manifest['sha256'] == digest and manifest['size'] == len(setup_bytes), 'Manifest does not match the setup'

base = '/var/www/chilllauncher-download'
snapshot = f'{base}/updater-{VERSION}'


def remote(script, data=None, attempts=3):
    for attempt in range(attempts):
        result = subprocess.run([*ssh_command(), script], input=data, capture_output=True)
        if result.returncode == 0:
            return result.stdout.decode()
        # Password bots sometimes make sshd drop a new connection; retry those.
        if attempt + 1 == attempts:
            raise SystemExit('Remote step failed: ' + result.stderr.decode(errors='replace')[-400:])
        time.sleep(5)


remote(f'install -d -m 755 {snapshot}/launcher {snapshot}/release-{VERSION}')
remote(f'cat > {snapshot}/release-{VERSION}/{setup.name}.part', setup_bytes)
remote(f'cd {snapshot}/release-{VERSION} && echo "{digest}  {setup.name}.part" | sha256sum -c --quiet - '
       f'&& mv {setup.name}.part {setup.name}')
remote(f'cat > {snapshot}/launcher/latest.json', manifest_path.read_bytes())
previous = remote(f'readlink {base}/current || true').strip()
remote(f'chmod -R a+rX {snapshot} && ln -sfn {snapshot} {base}/current.new && mv -T {base}/current.new {base}/current')
# Keep this release and the one it replaced; drop older snapshots.
keep = {snapshot, previous}
listing = remote(f'find {base} -mindepth 1 -maxdepth 1 -type d -name "updater-*"').split()
for folder in listing:
    if folder not in keep:
        remote(f'rm -rf -- {folder}')
print('Snapshot', snapshot, 'is current; kept', sorted(keep - {''}))

# Public checks: the manifest from here, the full setup through Cloudflare from the server (faster link).
request = Request('https://download.chillpaiper.ru/launcher/latest.json', headers={'User-Agent': f'ChillLauncher/{VERSION}', 'Cache-Control': 'no-cache'})
with urlopen(request, timeout=45) as response:
    assert 'no-store' in response.headers.get('Cache-Control', '').lower(), 'latest.json must not be cached'
    assert json.load(response) == manifest, 'Public manifest differs'
public = remote(f"curl -fsS -A 'ChillLauncher/{VERSION}' '{manifest['url']}' | sha256sum").split()[0]
assert public == digest, 'Public setup differs'
print('Public updater manifest and setup verified:', manifest['url'], len(setup_bytes), 'bytes')
