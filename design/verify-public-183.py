"""Verify the public page, release checksums and current deployment marker."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import argparse
import hashlib
import json
import re
import subprocess
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument('--deployment', required=True)
args = parser.parse_args()
assert re.fullmatch(r'[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}', args.deployment)
ORIGIN = 'https://download.chillpaiper.ru'
urls = {'marker': ORIGIN+'/deployment-id.txt?verify='+args.deployment,
    'page': ORIGIN+'/?verify='+args.deployment,
    'hashes': ORIGIN+'/release-1.8.3/SHA256SUMS.txt?build=20261008-ui183',
    'update': ORIGIN+'/launcher/latest.json?verify='+args.deployment}
def read(item):
    name, url = item
    result = subprocess.run(['C:/Windows/System32/curl.exe','--fail','--silent','--show-error',
        '--max-time','25','--max-filesize','1048576',url],capture_output=True,creationflags=0x08000000)
    if result.returncode: raise RuntimeError(f'Public {name}: curl {result.returncode}')
    return name,result.stdout
with ThreadPoolExecutor(max_workers=3) as pool: data=dict(pool.map(read,urls.items()))
assert data['marker'].decode().strip()==args.deployment
page=data['page'].decode('utf-8')
for filename in ['ChillLauncher-Setup-1.8.3.exe','ChillLauncher.exe']:
    assert f'release-1.8.3/{filename}?build=20261008-ui183' in page
    result=subprocess.run(['C:/Windows/System32/curl.exe','--fail','--silent','--show-error','--head',
        '--max-time','25',ORIGIN+'/release-1.8.3/'+filename+'?build=20261008-ui183'],capture_output=True,creationflags=0x08000000)
    assert result.returncode==0
    lengths=re.findall(rb'^content-length:\s*(\d+)\s*$',result.stdout,re.MULTILINE|re.IGNORECASE)
    assert lengths and int(lengths[-1])==(ROOT/'release-1.8.3'/filename).stat().st_size
assert '1.8.3 · RU / EN' in page
assert data['hashes']==(ROOT/'release-1.8.3/SHA256SUMS.txt').read_bytes()
assert json.loads(data['update']) == json.loads((ROOT/'download-site-beta/launcher/latest.json').read_bytes())
print('Public 1.8.3 page, deployment marker, binary lengths, checksums and updater metadata match')

def verify_binary(filename):
    local = ROOT / 'release-1.8.3' / filename
    expected = hashlib.sha256(local.read_bytes()).hexdigest()
    digest = hashlib.sha256()
    size = 0
    request = Request(ORIGIN+'/release-1.8.3/'+filename+'?build=20261008-ui183',
        headers={'User-Agent':'ChillLauncher/1.8.3'})
    with urlopen(request, timeout=45) as response:
        for block in iter(lambda: response.read(1048576), b''):
            size += len(block)
            assert size <= local.stat().st_size, 'Public binary exceeds expected size'
            digest.update(block)
    assert size == local.stat().st_size and digest.hexdigest() == expected
    print('Full public binary verified:', filename, size, expected)

with ThreadPoolExecutor(max_workers=2) as pool:
    list(pool.map(verify_binary, ['ChillLauncher.exe','ChillLauncher-Setup-1.8.3.exe']))

request = Request(ORIGIN+'/launcher/latest.json?check='+args.deployment,
    headers={'User-Agent':'ChillLauncher/1.8.3', 'Cache-Control':'no-cache'})
with urlopen(request, timeout=25) as response:
    assert 'no-store' in response.headers.get('Cache-Control','').lower()
    assert json.load(response) == json.loads(data['update'])
print('Launcher User-Agent and no-store update metadata verified')

for previous in ['1.8.2','1.8.1','1.8.0','1.7.8']:
    for filename in ['ChillLauncher.exe',f'ChillLauncher-Setup-{previous}.exe']:
        request = Request(ORIGIN+f'/release-{previous}/'+filename, method='HEAD',
            headers={'User-Agent':'ChillLauncher/1.8.3'})
        with urlopen(request, timeout=25) as response:
            assert int(response.headers['Content-Length']) == (ROOT/f'release-{previous}'/filename).stat().st_size
print('Previous 1.8.2, 1.8.1, 1.8.0 and 1.7.8 downloads remain available')
print('Deployment:',args.deployment)

with urlopen(Request(ORIGIN+'/google3d6c0f92114ea1a6.html', headers={'User-Agent':'ChillLauncher/1.8.3'}),timeout=25) as response:
    assert response.status == 200 and response.read() == (ROOT/'download-site-beta/google3d6c0f92114ea1a6.html').read_bytes()
print('Google verification file remains public and exact')
