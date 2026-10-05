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
TAG = 'v1.7.8'
parser = argparse.ArgumentParser()
parser.add_argument('--publish', action='store_true')
parser.add_argument('--verify', action='store_true')
parser.add_argument('--source-commit', required=True)
parser.add_argument('--replace-existing', action='store_true', help='User-requested rebuild under the same version; old assets are renamed, not deleted')
parser.add_argument('--expected-previous-commit', help='Exact tag guard for replacing a published build')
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
        with urllib.request.urlopen(req, timeout=180) as response: return json.load(response)
    except urllib.error.HTTPError as error:
        raise SystemExit(f'GitHub HTTP {error.code}; stopped without printing credentials')

repo = request('/repos/' + REPO)
if not repo['private']: raise SystemExit('Repository must remain private')
branch = request('/repos/' + REPO + '/branches/main')
if branch['commit']['sha'] != args.source_commit: raise SystemExit('Remote main does not contain the expected current source commit')
assets = [ROOT / 'release-1.7.8' / name for name in ['ChillLauncher-Setup-1.7.8.exe', 'ChillLauncher.exe', 'Wintun-LICENSE.txt', 'SHA256SUMS.txt']]
if not all(path.is_file() for path in assets): raise SystemExit('Missing release files')
releases = request('/repos/' + REPO + '/releases?per_page=10')
release = next((item for item in releases if item['tag_name'] == TAG), None)
if args.publish:
    notes = (ROOT / 'design/release-notes-178.md').read_text(encoding='utf-8')
    if release and not release['draft']:
        if not args.replace_existing or not re.fullmatch('[a-f0-9]{40}', args.expected_previous_commit or ''):
            raise SystemExit('Published release replacement requires the explicit rebuild flag and previous commit guard')
        current_tag = request('/repos/' + REPO + '/git/ref/tags/' + TAG)
        if current_tag['object']['type'] != 'commit' or current_tag['object']['sha'] not in [args.expected_previous_commit, args.source_commit]:
            raise SystemExit('Release tag changed unexpectedly; no published assets were changed')
    if release is None:
        release = request('/repos/' + REPO + '/releases', {'tag_name': TAG,
            'target_commitish': args.source_commit, 'name': 'ChillLauncher 1.7.8',
            'body': notes, 'draft': True, 'prerelease': False}, 'POST')
    existing = {asset['name']: asset for asset in release['assets']}
    for path in assets:
        expected = 'sha256:' + hashlib.sha256(path.read_bytes()).hexdigest()
        if path.name in existing and existing[path.name].get('digest') != expected and args.replace_existing:
            previous = existing[path.name]
            digest = previous.get('digest', '')
            if not re.fullmatch('sha256:[a-f0-9]{64}', digest): raise SystemExit('Previous asset has no verified SHA256 digest')
            backup_name = path.name + '.previous-' + digest[7:15]
            if backup_name in existing: raise SystemExit('Asset backup name already exists; stopped without deleting either file')
            request('/repos/' + REPO + '/releases/assets/' + str(previous['id']), {'name': backup_name, 'label': 'Previous 1.7.8 build'}, 'PATCH')
            del existing[path.name]
            print('Preserved previous asset:', backup_name)
        if path.name in existing:
            uploaded = existing[path.name]
        else:
            uploaded = request(f'https://uploads.github.com/repos/{REPO}/releases/{release["id"]}/assets?name=' + quote(path.name), path.read_bytes(), 'POST', 'application/octet-stream')
        if uploaded.get('digest') != expected or uploaded['size'] != path.stat().st_size:
            raise SystemExit('Asset differs; draft preserved without replacing files: ' + path.name)
        print('Verified upload:', path.name)
    if args.replace_existing:
        tag_path = '/repos/' + REPO + '/git/refs/tags/' + TAG
        current_tag = request('/repos/' + REPO + '/git/ref/tags/' + TAG)
        if current_tag['object']['sha'] != args.source_commit:
            if current_tag['object']['sha'] != args.expected_previous_commit: raise SystemExit('Tag guard failed before update')
            # The new main commit descends from the prior build; no forced branch push.
            request(tag_path, {'sha': args.source_commit, 'force': False}, 'PATCH')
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
