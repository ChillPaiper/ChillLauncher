"""Verify the public page, release checksums and current deployment marker."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import argparse
import json
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument('--deployment', required=True)
args = parser.parse_args()
assert re.fullmatch(r'[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}', args.deployment)
ORIGIN = 'https://download.chillpaiper.ru'
urls = {'marker': ORIGIN+'/deployment-id.txt?verify='+args.deployment,
    'page': ORIGIN+'/?verify='+args.deployment,
    'hashes': ORIGIN+'/release-1.8.0/SHA256SUMS.txt?build=20261005-end',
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
for filename in ['ChillLauncher-Setup-1.8.0.exe','ChillLauncher.exe']:
    assert f'release-1.8.0/{filename}?build=20261005-end' in page
    result=subprocess.run(['C:/Windows/System32/curl.exe','--fail','--silent','--show-error','--head',
        '--max-time','25',ORIGIN+'/release-1.8.0/'+filename+'?build=20261005-end'],capture_output=True,creationflags=0x08000000)
    assert result.returncode==0
    lengths=re.findall(rb'^content-length:\s*(\d+)\s*$',result.stdout,re.MULTILINE|re.IGNORECASE)
    assert lengths and int(lengths[-1])==(ROOT/'release-1.8.0'/filename).stat().st_size
assert '1.8.0 · RU / EN' in page
assert data['hashes']==(ROOT/'release-1.8.0/SHA256SUMS.txt').read_bytes()
assert json.loads(data['update']) == json.loads((ROOT/'download-site-beta/launcher/latest.json').read_bytes())
print('Public 1.8.0 page, deployment marker, binary lengths, checksums and updater metadata match')
print('Deployment:',args.deployment)
