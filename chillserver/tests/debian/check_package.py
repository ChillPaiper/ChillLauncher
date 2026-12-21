"""Проверка .deb без dpkg. Запуск из корня: python tests/debian/check_package.py [файл.deb]."""
import hashlib
import io
from pathlib import Path, PurePosixPath
import sys
import tarfile


def members(data):
    """Формат ar, в котором dpkg получает три части пакета."""
    if data[:8] != b"!<arch>\n":
        raise ValueError("Нет заголовка ar")
    offset = 8
    while offset < len(data):
        header = data[offset:offset + 60]
        if header[58:] != b"\x60\n":
            raise ValueError("Повреждён заголовок записи ar")
        name = header[:16].decode("ascii").strip().rstrip("/")
        size = int(header[48:58])
        offset += 60
        if size < 0 or offset + size > len(data):
            raise ValueError(f"Недопустимый размер записи {name}")
        yield name, data[offset:offset + size]
        offset += size + (size % 2)


def unpack(blob):
    folders, files = {PurePosixPath(".")}, {}
    with tarfile.open(fileobj=io.BytesIO(blob), mode="r:gz") as archive:
        for entry in archive:
            path = PurePosixPath(entry.name)
            if path.is_absolute() or ".." in path.parts or path in files or path in folders:
                raise ValueError(f"Неверный или повторный путь {entry.name}")
            # dpkg на чистом образе не создаёт недостающие родительские каталоги.
            if path.parent not in folders:
                raise ValueError(f"{path} идёт до каталога {path.parent}")
            if entry.uid != 0 or entry.gid != 0 or entry.mode & 0o7022:
                raise ValueError(f"Проверь владельца и права {path}")
            if entry.isdir():
                folders.add(path)
            elif entry.isfile():
                files[path] = (archive.extractfile(entry).read(), entry.mode)
            else:
                raise ValueError(f"Неожиданный тип файла {path}")
    return {str(k): v for k, v in files.items()}


def check(package):
    parts = list(members(package.read_bytes()))
    if [name for name, _ in parts] != ["debian-binary", "control.tar.gz", "data.tar.gz"] or parts[0][1] != b"2.0\n":
        raise ValueError("Неверная структура .deb")
    metadata = unpack(parts[1][1])
    payload = unpack(parts[2][1])
    for name in ("postinst", "prerm", "postrm"):
        script, mode = metadata[name]
        if mode != 0o755 or not script.startswith(b"#!/bin/sh\n") or b"\r" in script:
            raise ValueError(f"Неверный формат скрипта {name}")
    for name in ("usr/bin/chillctl", "usr/bin/chill-rooms-host", "usr/lib/chillserver/tun"):
        if payload[name][1] != 0o755:
            raise ValueError(f"Неисполняемый файл {name}")
    for unit in ("chillserver.service", "chillserver-tun.service",
                 "chillserver-rooms.socket", "chillserver-rooms@.service"):
        if payload["usr/lib/systemd/system/" + unit][1] != 0o644:
            raise ValueError(f"Проверь права {unit}")
    expected = {}
    for line in metadata["md5sums"][0].decode("utf-8").splitlines():
        digest, name = line.split("  ", 1)
        expected[name] = digest
    actual = {name: hashlib.md5(data, usedforsecurity=False).hexdigest() for name, (data, _) in payload.items()}
    if expected != actual:
        raise ValueError("Состав или контрольные суммы файлов отличаются от md5sums")
    print(f"{package.name}: OK ({len(actual)} files)")


if __name__ == "__main__":
    if len(sys.argv) > 1:
        check(Path(sys.argv[1]))
    else:
        directory = Path(__file__).resolve().parents[2] / "dist"
        candidates = sorted(directory.glob("chillserver_*_amd64.deb"))
        if not candidates:
            raise SystemExit("Сначала собери .deb через tools/package.py")
        for path in candidates:
            check(path)
