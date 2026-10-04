"""Prepare release tooling and versions while retaining all prior releases."""
from pathlib import Path
import re

root = Path(__file__).resolve().parents[1]
for relative in ['package.json', 'package-lock.json', 'src-tauri/Cargo.toml', 'src-tauri/tauri.conf.json',
    'installer/src-tauri/Cargo.toml', 'installer/src-tauri/tauri.conf.json', 'uninstaller/Cargo.toml',
    'src/index.html', 'installer/src/index.html', 'download-site-beta/index.html', 'README.md',
    'src-tauri/src/version/mirror.rs', 'src-tauri/src/mods/curseforge.rs', 'src-tauri/src/vpn_rooms.rs']:
    p = root / relative
    data = p.read_bytes().replace(b'1.7.3', b'1.7.6')
    if relative == 'download-site-beta/index.html': data = data.replace(b'20261004-mirrors', b'20261004-rooms')
    p.write_bytes(data)
for relative, name in [('src-tauri/Cargo.lock','craft-launcher'),('installer/src-tauri/Cargo.lock','installer'),('uninstaller/Cargo.lock','uninstaller')]:
    p = root / relative
    data = p.read_bytes()
    data = re.sub(rb'(name = "'+name.encode()+rb'"\r?\nversion = ")1\.7\.3', rb'\g<1>1.7.6', data)
    p.write_bytes(data)
for name, suffix in [('build-release','.ps1'),('verify-release','.py'),('deploy-download-site-new','.ps1'),('apply-download-site-new','.sh'),('github-release','.py'),('source-audit','.py')]:
    data = (root / 'design' / f'{name}-173{suffix}').read_text(encoding='utf-8').replace('1.7.3','1.7.6').replace('-173','-176')
    if name == 'deploy-download-site-new':
        data = data.replace("    'release-1.7.2/ChillLauncher.exe',", "    'release-1.7.3/ChillLauncher.exe',\n    'release-1.7.3/ChillLauncher-Setup-1.7.3.exe',\n    'release-1.7.3/SHA256SUMS.txt',\n    'release-1.7.3/Wintun-LICENSE.txt',\n    'release-1.7.2/ChillLauncher.exe',")
    if name == 'source-audit':
        data = data.replace("'design/extract-ui-messages-176.mjs', 'design/preview-language-176.mjs'", "'design/preview-language-173.mjs', 'design/deploy-vpn-update-176.ps1', 'design/apply-vpn-update-176.sh'")
    (root / 'design' / f'{name}-176{suffix}').write_text(data, encoding='utf-8', newline='\n')
for name,suffix in [('deploy-vpn-update','.ps1'),('apply-vpn-update','.sh')]:
    data = (root/'design'/f'{name}{suffix}').read_text(encoding='utf-8')
    if suffix == '.ps1': data=data.replace('_work168/vpn-update','_work176/vpn-update').replace('apply-vpn-update.sh','apply-vpn-update-176.sh')
    (root/'design'/f'{name}-176{suffix}').write_text(data,encoding='utf-8',newline='\n')
print('1.7.6 prepared; all prior releases retained')
