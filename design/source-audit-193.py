"""List the explicit source snapshot and scan it without printing secret values."""
from pathlib import Path
import re
import subprocess

root = Path(__file__).resolve().parents[1]
source_dirs = ['.github', 'src', 'src-tauri', 'installer', 'uninstaller', 'vpn-service', 'mirror-service', 'auth-service', 'setup-common', 'rooms-service', 'download-site-beta']
explicit = ['design/verify-download-site-193.mjs', 'design/linux/actions-release.py', 'design/linux/package-release.py', 'design/linux/package-arch.sh', 'design/linux/INSTALL-LINUX.md', '.gitignore', 'README.md', 'package.json', 'package-lock.json',
    'design/build-release-193.ps1', 'design/verify-release-193.py',
    'design/deploy-download-site-new-193.ps1', 'design/apply-download-site-new-193.sh',
    'design/github-release-193.py', 'design/source-audit-193.py', 'design/release-notes-193.md',
     'design/preview-setup-182.mjs', 'design/verify-public-193.py', 'design/verify-art-182.py', 'design/seasonal-art-182-prompts.json', 'design/configure-curseforge-181.py', 'design/verify-curseforge-182.py', 'design/publish-google-verification.py']
listed = subprocess.check_output(['git', 'ls-files', '--cached', '--others', '--exclude-standard', '-z', '--', *source_dirs, *explicit], cwd=root)
# Files deleted in the working tree stay in the index until the next commit; skip them.
paths = sorted(p for p in set(p.decode('utf-8') for p in listed.split(b'\0') if p) if (root / p).is_file())
patterns = [
    re.compile(rb'\$2[aby]\$[0-9]{2}\$[A-Za-z0-9./]{53}'),
    re.compile(rb'-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----'),
    re.compile(rb'gh[pousr]_[A-Za-z0-9]{30,}'),
    re.compile(rb'github_pat_[A-Za-z0-9_]{30,}'),
    re.compile(rb'ya29\.[A-Za-z0-9_-]{25,}'),
    re.compile(rb'1//[A-Za-z0-9_-]{35,}'),
    re.compile(rb'AKIA[0-9A-Z]{16}'),
    re.compile(rb'(?i)["\'](?:access_token|refresh_token|client_secret|password|api_key|secret_key)["\']\s*:\s*["\'][A-Za-z0-9_./+=-]{16,}["\']'),
]
failures = []
for relative in paths:
    path = root / relative
    if any(p.startswith(('release-', '_work')) or p in ['target', 'node_modules'] for p in path.relative_to(root).parts[:-1]) or path.suffix.lower() in ['.exe', '.msi', '.key', '.pem', '.log'] or path.name.startswith('.env'):
        failures.append((relative, 'non-source/credential path')); continue
    data = path.read_bytes()
    if len(data) > 40 * 1024 * 1024:
        failures.append((relative, 'oversized source asset'))
    if b'\0' not in data and any(pattern.search(data) for pattern in patterns):
        failures.append((relative, 'possible credential literal'))
if failures:
    for relative, reason in failures: print(relative + ': ' + reason)
    raise SystemExit('Source audit requires review; values were not printed')
(root / 'design/source-files-193.txt').write_text('\n'.join(paths) + '\n', encoding='utf-8')
print(f'Explicit source snapshot: {len(paths)} files, {sum((root / p).stat().st_size for p in paths):,} bytes')
print('Credential literal/path audit: passed; generated artifacts and local reports excluded')
