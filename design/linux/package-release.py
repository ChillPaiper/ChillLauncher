"""Prepare native Linux installers; Arch packaging runs in the official Arch image."""
from pathlib import Path
import argparse
import hashlib
import json
import shutil
import subprocess

root = Path(__file__).resolve().parents[2]
version = json.loads((root / 'package.json').read_text())['version']
dest = root / f'release-{version}'
dest.mkdir(exist_ok=True)
parser = argparse.ArgumentParser()
parser.add_argument('--finalize', action='store_true')
args = parser.parse_args()
deb_name = f'ChillLauncher-{version}-linux-amd64.deb'
if not args.finalize:
    bundle = root / 'src-tauri/target/release/bundle'
    for folder, pattern, name in [('deb', f'*_{version}_*.deb', deb_name), ('appimage', f'*_{version}_*.AppImage', f'ChillLauncher-{version}-linux-x86_64.AppImage')]:
        sources = list((bundle / folder).glob(pattern))
        assert len(sources) == 1, (folder, sources)
        shutil.copy2(sources[0], dest / name)
    digest = hashlib.sha256((dest / deb_name).read_bytes()).hexdigest()
    (dest / 'PKGBUILD').write_text(f'''# Precompiled ChillLauncher; no Rust/Node compilation is needed.
pkgname=chilllauncher-bin
pkgver={version}
pkgrel=1
pkgdesc='Minecraft Java launcher'
arch=('x86_64')
url='https://download.chillpaiper.ru/'
license=('custom')
depends=('webkit2gtk-4.1' 'gtk3' 'openssl' 'dbus' 'xdg-utils')
optdepends=('gnome-keyring: account token storage' 'polkit: rooms' 'iproute2: rooms')
provides=('chilllauncher')
conflicts=('chilllauncher')
options=('!strip')
source=('{deb_name}')
sha256sums=('{digest}')
noextract=('{deb_name}')
package() {{
  local data
  data=$(bsdtar -tf "$srcdir/{deb_name}" | sed -n '/^data\\.tar/p')
  test -n "$data"
  bsdtar -xOf "$srcdir/{deb_name}" "$data" | bsdtar -xf - -C "$pkgdir"
}}
''', encoding='utf-8')
    (dest / 'SOURCE_COMMIT.txt').write_text(subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip() + '\n')
else:
    names = [deb_name, f'ChillLauncher-{version}-linux-x86_64.AppImage', f'ChillLauncher-{version}-linux-x86_64.pkg.tar.zst']
    for name in names:
        assert (dest / name).is_file(), name
    shutil.copy2(root / 'design/linux/INSTALL-LINUX.md', dest / 'INSTALL-LINUX.md')
    files = sorted(dest.iterdir())
    (dest / 'SHA256SUMS-LINUX.txt').write_text(''.join(f'{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n' for path in files if path.is_file() and path.name != 'SHA256SUMS-LINUX.txt'))
    print('Linux installers ready:', ', '.join(names))
