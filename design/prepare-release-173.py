"""Prepare 1.7.3 while retaining every previous release and deployment script."""
from pathlib import Path
import re

root = Path(__file__).resolve().parents[1]
for relative in [
    'package.json', 'package-lock.json', 'src-tauri/Cargo.toml', 'src-tauri/tauri.conf.json',
    'installer/src-tauri/Cargo.toml', 'installer/src-tauri/tauri.conf.json', 'uninstaller/Cargo.toml',
    'src/index.html', 'installer/src/index.html', 'download-site-beta/index.html',
    'src-tauri/src/version/mirror.rs', 'src-tauri/src/mods/curseforge.rs',
]:
    path = root / relative
    path.write_text(path.read_text(encoding='utf-8').replace('1.7.2', '1.7.3'), encoding='utf-8', newline='\n')
for relative, name in [('src-tauri/Cargo.lock', 'craft-launcher'), ('installer/src-tauri/Cargo.lock', 'installer'), ('uninstaller/Cargo.lock', 'uninstaller')]:
    path = root / relative
    content = re.sub(r'(name = "' + name + r'"\nversion = ")1\.7\.2(")', r'\g<1>1.7.3\2', path.read_text(encoding='utf-8'))
    path.write_text(content, encoding='utf-8', newline='\n')
path = root / 'src-tauri/src/vpn_rooms.rs'
path.write_text(path.read_text(encoding='utf-8').replace('["ChillLauncher", "Network", "1.7.2"]', '["ChillLauncher", "Network", "1.7.3"]'), encoding='utf-8', newline='\n')
for name, suffix in [('build-release', '.ps1'), ('verify-release', '.py'), ('deploy-download-site-new', '.ps1'), ('apply-download-site-new', '.sh')]:
    content = (root / 'design' / f'{name}-172{suffix}').read_text(encoding='utf-8').replace('1.7.2', '1.7.3').replace('-172', '-173')
    if name == 'deploy-download-site-new':
        content = content.replace("    'release-1.6.10/ChillLauncher.exe',", "    'release-1.7.2/ChillLauncher.exe',\n    'release-1.7.2/ChillLauncher-Setup-1.7.2.exe',\n    'release-1.7.2/SHA256SUMS.txt',\n    'release-1.7.2/Wintun-LICENSE.txt',\n    'release-1.6.10/ChillLauncher.exe',")
    (root / 'design' / f'{name}-173{suffix}').write_text(content, encoding='utf-8', newline='\n')
print('Release 1.7.3 prepared; prior release assets retained')
