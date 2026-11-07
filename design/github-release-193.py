"""Publish verified binaries only after the matching private source commit is on main."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import urllib.error
import urllib.request
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
REPO = 'ChillPaiper/ChillLauncher'
TAG = 'v1.9.3'
parser = argparse.ArgumentParser()
parser.add_argument('--publish', action='store_true')
parser.add_argument('--verify', action='store_true')
parser.add_argument('--source-commit', required=True)
args = parser.parse_args()
if not re.fullmatch('[a-f0-9]{40}', args.source_commit): raise SystemExit('Expected full source commit SHA')
env = {**os.environ, 'GIT_TERMINAL_PROMPT': '0', 'GCM_INTERACTIVE': 'never'}
result = subprocess.run(['git', 'credential', 'fill'], input='protocol=https\nhost=github.com\n\n', text=True, capture_output=True, env=env)
fields = dict(line.split('=', 1) for line in result.stdout.splitlines() if '=' in line)
token = fields.get('password')
if not token: raise SystemExit('GitHub login unavailable; no credentials printed')

def request(path, data=None, method=None, content_type='application/json'):
    body = json.dumps(data).encode() if isinstance(data, dict) else data
    url = path if path.startswith('https://uploads.github.com/') else 'https://api.github.com' + path
    req = urllib.request.Request(url, data=body, method=method, headers={
        'Authorization': 'Bearer ' + token, 'Accept': 'application/vnd.github+json',
        'X-GitHub-Api-Version': '2022-11-28', 'User-Agent': 'ChillLauncher-release-publisher'})
    if body is not None: req.add_header('Content-Type', content_type)
    try:
        # Uploads of the 88 MB AppImage can outlast 180 s on a slow uplink.
        with urllib.request.urlopen(req, timeout=1800 if url.startswith('https://uploads.github.com/') else 180) as response: return json.load(response)
    except urllib.error.HTTPError as error:
        raise SystemExit(f'GitHub HTTP {error.code}; stopped without printing credentials')

repo = request('/repos/' + REPO)
if not repo['private']: raise SystemExit('Repository must remain private')
branch = request('/repos/' + REPO + '/branches/main')
if branch['commit']['sha'] != args.source_commit:
    if args.publish: raise SystemExit('Remote main does not contain the expected current source commit')
    comparison = request('/repos/' + REPO + '/compare/' + args.source_commit + '...' + branch['commit']['sha'])
    if comparison['status'] not in ['identical', 'ahead']:
        raise SystemExit('Remote main does not descend from the tagged release source commit')
assets = [ROOT / 'release-1.9.3' / name for name in ['ChillLauncher-Setup-1.9.3.exe', 'ChillLauncher.exe', 'Wintun-LICENSE.txt', 'SHA256SUMS.txt', 'ChillLauncher-1.9.3-linux-amd64.deb', 'ChillLauncher-1.9.3-linux-x86_64.AppImage', 'ChillLauncher-1.9.3-linux-x86_64.pkg.tar.zst', 'INSTALL-LINUX.md']]
if not all(path.is_file() for path in assets): raise SystemExit('Missing release files')
releases = request('/repos/' + REPO + '/releases?per_page=10')
release = next((item for item in releases if item['tag_name'] == TAG), None)
if args.publish:
    notes = (ROOT / 'design/release-notes-193.md').read_text(encoding='utf-8')
    if release and not release['draft']:
        raise SystemExit('Release 1.9.3 is already published; use --verify without changing assets or tags')
    if release is None:
        release = request('/repos/' + REPO + '/releases', {'tag_name': TAG,
            'target_commitish': args.source_commit, 'name': 'ChillLauncher 1.9.3',
            'body': notes, 'draft': True, 'prerelease': False}, 'POST')
    existing = {asset['name']: asset for asset in release['assets']}
    for path in assets:
        expected = 'sha256:' + hashlib.sha256(path.read_bytes()).hexdigest()
        if path.name in existing:
            uploaded = existing[path.name]
        else:
            uploaded = request(f'https://uploads.github.com/repos/{REPO}/releases/{release["id"]}/assets?name=' + quote(path.name), path.read_bytes(), 'POST', 'application/octet-stream')
        if uploaded.get('digest') != expected or uploaded['size'] != path.stat().st_size:
            raise SystemExit('Asset differs; draft preserved without replacing files: ' + path.name)
        print('Verified upload:', path.name)
    release = request('/repos/' + REPO + '/releases/' + str(release['id']), {'draft': False, 'body': notes, 'target_commitish': args.source_commit}, 'PATCH')
if not release or release['draft']: raise SystemExit('Published release unavailable')
tag = request('/repos/' + REPO + '/git/ref/tags/' + TAG)
if tag['object']['sha'] != args.source_commit: raise SystemExit('Release tag does not match the source commit')
uploaded = {asset['name']: asset for asset in release['assets']}
for path in assets:
    asset = uploaded.get(path.name, {})
    if asset.get('digest') != 'sha256:' + hashlib.sha256(path.read_bytes()).hexdigest() or asset.get('size') != path.stat().st_size:
        raise SystemExit('Release verification failed: ' + path.name)
print('Private repository source and release tag:', args.source_commit)
print('Release:', release['html_url'])
