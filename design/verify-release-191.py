"""Verify the 1.9.1 setup embeds the exact launcher and uninstaller."""
from pathlib import Path
import gzip
import hashlib

root = Path(__file__).resolve().parents[1]
release = root / "release-1.9.1"
site = root / "download-site-beta/release-1.9.1"
portable = release / "ChillLauncher.exe"
setup = release / "ChillLauncher-Setup-1.9.1.exe"
payloads = list((root / "installer/src-tauri/target/release/build").glob("installer-*/out/payload.gz"))
assert payloads, "No embedded setup payload found"
latest_payload = max(payloads, key=lambda path: path.stat().st_mtime_ns)
embedded_uninstaller = latest_payload.with_name("Uninstall.exe")
uninstaller = root / "uninstaller/target/release/uninstaller.exe"

def digest(data):
    return hashlib.sha256(data).hexdigest()

launcher_hash = digest(portable.read_bytes())
assert (root / 'src-tauri/embedded/chill-vpn-helper.exe').read_bytes() in portable.read_bytes(), 'Launcher does not contain the current Go helper'
compressed_payload = latest_payload.read_bytes()
with gzip.open(latest_payload, "rb") as payload_stream:
    embedded_hash = digest(payload_stream.read())
assert launcher_hash == embedded_hash, "Setup embeds a different launcher binary"
assert embedded_uninstaller.is_file(), "Setup has no embedded uninstaller"
uninstaller_bytes = embedded_uninstaller.read_bytes()
assert digest(uninstaller_bytes) == digest(uninstaller.read_bytes()), "Setup embeds a different uninstaller"
setup_bytes = setup.read_bytes()
assert compressed_payload in setup_bytes, "Shipped setup does not contain the checked launcher"
assert uninstaller_bytes in setup_bytes, "Shipped setup does not contain the checked uninstaller"
assert launcher_hash == digest((site / portable.name).read_bytes()), "Site portable differs"
assert digest(setup_bytes) == digest((site / setup.name).read_bytes()), "Site setup differs"
print("Launcher SHA256:", launcher_hash)
print("Setup SHA256:", digest(setup_bytes))
print("Embedded payloads and site downloads match release: yes")
checksums = []
names = ['ChillLauncher.exe', 'ChillLauncher-Setup-1.9.1.exe', 'Wintun-LICENSE.txt']
linux_names = ['ChillLauncher-1.9.1-linux-amd64.deb', 'ChillLauncher-1.9.1-linux-x86_64.AppImage', 'ChillLauncher-1.9.1-linux-x86_64.pkg.tar.zst', 'INSTALL-LINUX.md']
if any((release / name).exists() for name in linux_names):
    assert all((release / name).is_file() for name in linux_names), 'Incomplete Linux release'
    names.extend(linux_names)
    for name in linux_names:
        (site / name).write_bytes((release / name).read_bytes())
for name in names:
    checksums.append(f'{digest((release / name).read_bytes())}  {name}')
(release / 'SHA256SUMS.txt').write_text('\n'.join(checksums) + '\n', encoding='utf-8', newline='\n')
for name in ['SHA256SUMS.txt', 'Wintun-LICENSE.txt']:
    (site / name).write_bytes((release / name).read_bytes())

import json
manifest = {'version':'1.9.1', 'url':'https://download.chillpaiper.ru/release-1.9.1/ChillLauncher-Setup-1.9.1.exe?build=20261031-release191', 'sha256':digest(setup_bytes), 'size':len(setup_bytes)}
updates = root / 'download-site-beta/launcher'
updates.mkdir(exist_ok=True)
(updates / 'latest.json').write_text(json.dumps(manifest, indent=2) + '\n', encoding='utf-8')
print('Update metadata matches verified installer: yes')
