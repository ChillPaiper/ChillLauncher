"""Build the portable Windows archives and the unsigned amd64 Debian package.

Run after compilation. Uses only Python's standard library. No installers are run.
"""
import argparse
import gzip
import hashlib
import io
import os
from pathlib import Path
import shutil
import stat
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "dist"
DEPLOY = ROOT / "deploy"
EPOCH = int(os.environ.get("SOURCE_DATE_EPOCH", "1767225600"))
DEB_VERSION = "1.0.0"
DEB = OUT / f"chillserver_{DEB_VERSION}_amd64.deb"
LINUX = ROOT / "target/x86_64-unknown-linux-musl/release/chillctl"


def raw(path):
    return path.read_bytes().replace(b"\r\n", b"\n")


def archive(items):
    output = io.BytesIO()
    with tarfile.open(mode="w", fileobj=output, format=tarfile.GNU_FORMAT) as tar:
        # dpkg creates directories from tar entries in order, not from file paths.
        dirs = {parent.as_posix() for name in items for parent in Path(name).parents
                if parent != Path(".")}
        for folder in sorted(dirs):
            entry = tarfile.TarInfo("./" + folder + "/")
            entry.type = tarfile.DIRTYPE
            entry.mode, entry.mtime = 0o755, EPOCH
            entry.uname = entry.gname = "root"
            tar.addfile(entry)
        for name, (payload, mode) in sorted(items.items()):
            item = tarfile.TarInfo("./" + name)
            item.size, item.mode, item.mtime = len(payload), mode, EPOCH
            item.uname = item.gname = "root"
            tar.addfile(item, io.BytesIO(payload))
    return gzip.compress(output.getvalue(), compresslevel=6, mtime=0)


def ar_record(name, content):
    header = f"{name + '/':<16}{EPOCH:<12}{0:<6}{0:<6}{100644:<8}{len(content):<10}" + chr(96) + "\n"
    if len(header) != 60:
        raise ValueError("ar field too wide")
    return header.encode("ascii") + content + b"\n" * (len(content) % 2)


def elf(path):
    data = path.read_bytes()
    if data[:6] != b"\x7fELF\x02\x01" or data[18:20] != b"\x3e\x00":
        raise ValueError(f"{path} is not ELF amd64")
    return data


def package_deb():
    files = {
        "usr/bin/chillctl": (elf(LINUX), 0o755),
        "usr/bin/chill-rooms-host": (elf(OUT / "chill-rooms-host"), 0o755),
        "usr/lib/chillserver/tun": (raw(DEPLOY / "tun"), 0o755),
        "usr/share/doc/chillserver/copyright": (raw(ROOT / "LICENSE"), 0o644),
    }
    for unit in ["chillserver.service", "chillserver-tun.service", "chillserver-rooms.socket", "chillserver-rooms@.service"]:
        files["usr/lib/systemd/system/" + unit] = (raw(DEPLOY / unit), 0o644)
    if (ROOT / "README.md").is_file():
        files["usr/share/doc/chillserver/README.md"] = (raw(ROOT / "README.md"), 0o644)
    size = sum((len(data) + 1023) // 1024 for data, _ in files.values())
    control = f"""Package: chillserver
Version: {DEB_VERSION}
Section: games
Priority: optional
Architecture: amd64
Maintainer: ChillPaiper <ChillPaiper@users.noreply.github.com>
Installed-Size: {size}
Depends: adduser, ca-certificates, curl, iproute2, python3, systemd
Description: ChillServer controller for Minecraft Java Edition
 Manage a stopped world or run a dedicated world with a local control socket.
 Optional direct-only connections use the ChillLauncher Rooms adapter.
 Minecraft server binaries are downloaded separately from upstream.
"""
    metadata = {k: (raw(DEPLOY / k), 0o755) for k in ("postinst", "prerm", "postrm")}
    metadata["control"] = (control.encode(), 0o644)
    metadata["md5sums"] = ("".join(
        f"{hashlib.md5(data, usedforsecurity=False).hexdigest()}  {name}\n"
        for name, (data, _) in files.items()).encode(), 0o644)
    data = b"!<arch>\n" + ar_record("debian-binary", b"2.0\n")
    data += ar_record("control.tar.gz", archive(metadata))
    data += ar_record("data.tar.gz", archive(files))
    DEB.write_bytes(data)
    print(DEB.name, len(data))
    return DEB


def zipped(name, paths):
    target = OUT / name
    with zipfile.ZipFile(target, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as z:
        for key, path in sorted(paths.items()):
            if path.is_symlink() or not path.is_file():
                raise ValueError(f"Bad input: {path}")
            zi = zipfile.ZipInfo(key, (2026, 1, 1, 0, 0, 0))
            zi.create_system = 3
            mode = 0o755 if path.name in {"postinst", "prerm", "postrm", "tun"} or path.suffix == ".sh" else 0o644
            zi.external_attr = (stat.S_IFREG | mode) << 16
            z.writestr(zi, path.read_bytes(), compress_type=zipfile.ZIP_DEFLATED)
    with zipfile.ZipFile(target) as z:
        failure = z.testzip()
        if failure:
            raise ValueError(f"CRC mismatch: {failure}")
    return target


def windows():
    folder = OUT / "windows-x64"
    folder.mkdir(exist_ok=True)
    shutil.copyfile(ROOT / "target/release/chillctl.exe", folder / "chillctl.exe")
    cmd = "chillctl-local.cmd"
    (folder / cmd).write_bytes(raw(DEPLOY / cmd).replace(b"\n", b"\r\n"))
    return zipped("ChillServer-Windows-x64.zip", {
        "chillctl.exe": folder / "chillctl.exe",
        cmd: folder / cmd,
        "README.md": ROOT / "README.md",
        "LICENSE": ROOT / "LICENSE",
    })


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--windows", action="store_true")
    parser.add_argument("--deb-only", action="store_true")
    args = parser.parse_args()
    OUT.mkdir(exist_ok=True)
    windows() if args.windows else package_deb()
