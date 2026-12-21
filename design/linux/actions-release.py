"""Inspect the Linux release build and download its artifacts without exposing credentials."""
import argparse
import io
import json
import os
from pathlib import Path
import subprocess
import urllib.error
import urllib.parse
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]
REPO = 'ChillPaiper/ChillLauncher'
VERSION = json.loads((ROOT / 'package.json').read_text(encoding='utf-8'))['version']
BRANCH = f'codex/release-{VERSION}'
p = argparse.ArgumentParser()
p.add_argument('mode', choices=['status', 'jobs', 'download', 'logs'])
p.add_argument('--run', type=int)
args = p.parse_args()
env = {**os.environ, 'GIT_TERMINAL_PROMPT': '0', 'GCM_INTERACTIVE': 'never'}
credential = subprocess.run(['git', 'credential', 'fill'], cwd=ROOT, input='protocol=https\nhost=github.com\n\n', text=True, capture_output=True, env=env)
fields = dict(line.split('=', 1) for line in credential.stdout.splitlines() if '=' in line)
token = fields.get('password')
if not token: raise SystemExit('GitHub login unavailable; no credentials printed')

class GitHubRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if urllib.parse.urlsplit(newurl).scheme != 'https':
            raise SystemExit('Refusing a non-HTTPS artifact redirect')
        redirected = super().redirect_request(req, fp, code, msg, headers, newurl)
        if urllib.parse.urlsplit(newurl).hostname != 'api.github.com':
            redirected.remove_header('Authorization')
        return redirected

opener = urllib.request.build_opener(GitHubRedirect())

def request(path, binary=False):
    req = urllib.request.Request('https://api.github.com/repos/' + REPO + path, headers={
        'Authorization': 'Bearer ' + token, 'Accept': 'application/vnd.github+json',
        'X-GitHub-Api-Version': '2022-11-28', 'User-Agent': 'ChillLauncher-preview-builder'})
    try:
        with opener.open(req, timeout=60) as response:
            data = response.read()
        return data if binary else json.loads(data)
    except urllib.error.HTTPError as error:
        raise SystemExit(f'GitHub HTTP {error.code}; credentials not printed')

repo = request('')
if repo['full_name'].lower() != REPO.lower(): raise SystemExit('Unexpected repository')
runs = request('/actions/workflows/linux-release.yml/runs?' + urllib.parse.urlencode({'branch': BRANCH, 'per_page': 5}))['workflow_runs']
if not runs:
    print('No build runs yet')
    raise SystemExit(0)
run = next((run for run in runs if run['id'] == args.run), None) if args.run else runs[0]
if run is None: raise SystemExit('Requested run is not on the preview branch')
print(json.dumps({key: run.get(key) for key in ['id', 'head_sha', 'status', 'conclusion', 'html_url']}, indent=2))
if args.mode in ['jobs', 'logs']:
    jobs = request(f'/actions/runs/{run["id"]}/jobs')['jobs']
    for job in jobs:
        print(json.dumps({'id': job['id'], 'name': job['name'], 'status': job['status'], 'conclusion': job['conclusion'],
            'steps': [{key: step.get(key) for key in ['name', 'status', 'conclusion']} for step in job['steps']]}))
        if args.mode == 'logs' and job['status'] == 'completed':
            output = ROOT / 'design/_worklinux'
            output.mkdir(exist_ok=True)
            path = output / f'job-{job["id"]}.log'
            path.write_bytes(request(f'/actions/jobs/{job["id"]}/logs', binary=True))
            print('Build log saved:', path.name)
if args.mode == 'download':
    if run['conclusion'] != 'success': raise SystemExit('Build did not succeed')
    # Website/publishing changes may follow the native build; every build input must still match.
    inputs = ['src', 'src-tauri', 'chillserver', 'crates', 'vpn-service', 'package.json', 'package-lock.json', 'design/linux/package-release.py', 'design/linux/package-arch.sh', 'design/linux/INSTALL-LINUX.md', '.github/workflows/linux-release.yml']
    if subprocess.run(['git', 'diff', '--quiet', run['head_sha'], '--', *inputs], cwd=ROOT).returncode:
        raise SystemExit('Linux build inputs differ from current checkout')
    artifacts = request(f'/actions/runs/{run["id"]}/artifacts')['artifacts']
    artifact = next(item for item in artifacts if item['name'] == 'ChillLauncher-Linux-release')
    archive = request(f'/actions/artifacts/{artifact["id"]}/zip', binary=True)
    dest = ROOT / f'release-{VERSION}'
    dest.mkdir(exist_ok=True)
    with zipfile.ZipFile(io.BytesIO(archive)) as files:
        for item in files.infolist():
            if item.is_dir(): continue
            if ':' in item.filename or '/' in item.filename or '\\' in item.filename or item.filename in ['', '.', '..']:
                raise SystemExit('Unexpected artifact path')
            (dest / item.filename).write_bytes(files.read(item))
    print('Artifacts downloaded:', ', '.join(path.name for path in dest.iterdir()))
