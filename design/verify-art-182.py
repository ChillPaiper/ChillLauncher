"""Inspect seasonal PNGs and optionally compare the published bytes."""
import argparse
import hashlib
import io
import json
from pathlib import Path
from urllib.request import Request, urlopen

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
THEMES = ROOT / "download-site-beta" / "themes" / "v2"
NAMES = ("autumn", "halloween", "winter", "new-year", "spring", "summer", "end")


def fetch(url):
    request = Request(url, headers={"User-Agent": "ChillLauncher-art-verification"})
    with urlopen(request, timeout=30) as response:
        return response.read()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--public", action="store_true")
    args = parser.parse_args()
    for name in NAMES:
        png = (THEMES / f"{name}.png").read_bytes()
        metadata = (THEMES / f"{name}.json").read_bytes()
        theme = json.loads(metadata)
        assert theme["id"] == name and theme["version"] == 1
        assert theme["revision"] == (3 if name == "end" else 4 if name in ("winter", "new-year") else 3)
        assert len(metadata) <= 16 * 1024
        assert 1024 < len(png) <= 8 * 1024 * 1024
        with Image.open(io.BytesIO(png)) as check:
            check.verify()
        with Image.open(io.BytesIO(png)) as image:
            image.load()
            assert image.format == "PNG" and image.mode == "RGBA"
            assert image.size == (1254, 1254)
            alpha = image.getchannel("A")
            assert alpha.getextrema() == (0, 255)
            visible_bounds = alpha.point(lambda a: 255 if a >= 128 else 0).getbbox()
            assert visible_bounds is not None
        digest = hashlib.sha256(png).hexdigest()
        if args.public:
            base = "https://download.chillpaiper.ru/themes/v2/"
            remote_png = fetch(f"{base}{name}.png?revision={theme['revision']}&verify={digest[:16]}")
            remote_metadata = fetch(f"{base}{name}.json?verify={digest[:16]}")
            assert remote_png == png, f"Published PNG differs: {name}"
            assert remote_metadata == metadata, f"Published metadata differs: {name}"
        print(f"{name}: revision {theme['revision']}, RGBA 1254x1254, {len(png)} bytes, SHA256 {digest}")
    print("Seasonal artwork verification passed" + (" (including public bytes)." if args.public else "."))


if __name__ == "__main__":
    main()
