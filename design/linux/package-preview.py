"""Stage the native packages and an offline Arch PKGBUILD; never publish a release."""
from pathlib import Path
import hashlib
import json
import shutil

root = Path(__file__).resolve().parents[2]
version = json.loads((root / 'package.json').read_text())['version']
dest = root / 'release-linux-preview'
dest.mkdir(exist_ok=True)
bundle = root / 'src-tauri/target/release/bundle'
deb = next((bundle / 'deb').glob('*.deb'))
image = next((bundle / 'appimage').glob('*.AppImage'))
deb_name = f'ChillLauncher-{version}-linux-amd64.deb'
for source, name in [(deb, deb_name), (image, f'ChillLauncher-{version}-linux-x86_64.AppImage')]:
    shutil.copy2(source, dest / name)
digest = hashlib.sha256(deb.read_bytes()).hexdigest()
(dest / 'PKGBUILD').write_text(f'''# Local preview: keep this file and {deb_name} in the same directory.
pkgname=chilllauncher-bin
pkgver={version}
pkgrel=1
pkgdesc='ChillLauncher Minecraft Java launcher (Linux preview)'
arch=('x86_64')
url='https://download.chillpaiper.ru/'
license=('custom')
depends=('webkit2gtk-4.1' 'gtk3' 'openssl' 'dbus' 'xdg-utils')
optdepends=('gnome-keyring: save account tokens in the system credential store')
source=('{deb_name}')
sha256sums=('{digest}')
noextract=('{deb_name}')
package() {{
  local data
  data=$(bsdtar -tf "$srcdir/{deb_name}" | sed -n '/^data\\.tar/p')
  bsdtar -xOf "$srcdir/{deb_name}" "$data" | bsdtar -xf - -C "$pkgdir"
}}
''', encoding='utf-8')
shutil.copy2(root / 'design/linux/TESTING.md', dest / 'TESTING.md')
files = sorted(path for path in dest.iterdir() if path.is_file() and path.name != 'SHA256SUMS.txt')
(dest / 'SHA256SUMS.txt').write_text(''.join(f'{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n' for path in files))
print('Linux preview staged:', ', '.join(path.name for path in files))
