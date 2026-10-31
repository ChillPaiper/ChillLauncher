"""Verify the published installer bytes, platform chooser and update metadata."""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
import argparse
import hashlib
import json
import re
from urllib.request import Request, urlopen

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument('--deployment', required=True)
args = parser.parse_args()
assert re.fullmatch(r'[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}', args.deployment)
origin = 'https://download.chillpaiper.ru'
def read(path, method=None):
    req = Request(origin + path, method=method, headers={'User-Agent':'ChillLauncher/1.9.1', 'Cache-Control':'no-cache'})
    return urlopen(req, timeout=45)
with read('/deployment-id.txt?check='+args.deployment) as response:
    assert response.read().decode().strip() == args.deployment
for name in ['index.html', 'downloads.js', 'downloads.css', 'google3d6c0f92114ea1a6.html']:
    with read(('/' if name == 'index.html' else '/'+name)+'?check='+args.deployment) as response:
        published = response.read()
        if name == 'index.html':
            # Cloudflare adds its analytics script to HTML after origin delivery.
            # Permit that one known CDN script; all source bytes must still match.
            published = re.sub(
                rb'<script type="module" src="https://static\.cloudflareinsights\.com/beacon\.min\.js/[a-z0-9]+" '
                rb'integrity="sha512-[A-Za-z0-9+/=]+" data-cf-beacon=\'[^<>\r\n]+\' crossorigin="anonymous"></script>\r?\n',
                b'', published, count=1)
        assert published == (root/'download-site-beta'/name).read_bytes(), name
with read('/launcher/latest.json?check='+args.deployment) as response:
    assert 'no-store' in response.headers.get('Cache-Control', '').lower()
    assert json.load(response) == json.loads((root/'download-site-beta/launcher/latest.json').read_bytes())
release = root/'release-1.9.1'
with read('/release-1.9.1/SHA256SUMS.txt?check='+args.deployment) as response:
    assert response.read() == (release/'SHA256SUMS.txt').read_bytes()
def verify(line):
    expected, name = line.split('  ', 1)
    size = 0
    digest = hashlib.sha256()
    with read('/release-1.9.1/'+name+'?check='+args.deployment) as response:
        for chunk in iter(lambda: response.read(1048576), b''):
            digest.update(chunk)
            size += len(chunk)
            assert size <= (release/name).stat().st_size, name
    assert size == (release/name).stat().st_size and digest.hexdigest() == expected, name
    print('Published file verified:', name, size, flush=True)
with ThreadPoolExecutor(max_workers=3) as pool:
    list(pool.map(verify, (release/'SHA256SUMS.txt').read_text().splitlines()))
# Older releases are no longer kept locally; the server must still serve them in full.
for previous in ['1.9.0','1.8.5','1.8.4','1.8.3','1.8.2','1.8.1']:
    for name in ['ChillLauncher.exe',f'ChillLauncher-Setup-{previous}.exe']:
        with read(f'/release-{previous}/{name}', method='HEAD') as response:
            assert int(response.headers['Content-Length']) > 1048576, f'release-{previous}/{name}'
print('Public 1.9.1 site, all installer checksums, updater and older downloads verified')
