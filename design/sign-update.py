"""Offline signing. Run with OpenSSL 3 and the final Authenticode-signed setup.
Set CHILL_UPDATE_PUBLIC_KEY to the 32-byte Ed25519 public key (hex) at build time.
CHILL_UPDATE_SIGNER_SHA256 is the hex SHA-256 digest of the DER leaf certificate.
Only publish latest.signed.json and the signed setup. Keep the private key offline.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("installer", type=Path)
    parser.add_argument("--key", type=Path, required=True, help="offline Ed25519 key in PEM format")
    parser.add_argument("--output", type=Path, default=Path("latest.signed.json"))
    args = parser.parse_args()
    m = re.fullmatch(r"ChillLauncher-Setup-([0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6})\.exe", args.installer.name)
    if not m or not 1024 <= args.installer.stat().st_size <= 150*1024*1024:
        parser.error("Unexpected installer name or size")
    version = m[1]
    url = f"https://download.chillpaiper.ru/release-{version}/{args.installer.name}"
    data = args.installer.read_bytes()
    size = len(data)
    digest = hashlib.sha256(data).hexdigest()
    message = f"ChillLauncher/v1\n{version}\n{url}\n{digest}\n{size}\n".encode("ascii")
    with tempfile.TemporaryDirectory() as work:
        payload = Path(work)/"payload"
        payload.write_bytes(message)
        signature = subprocess.check_output(["openssl","pkeyutl","-sign","-rawin","-inkey",str(args.key),"-in",str(payload)])
    if len(signature)!=64:
        parser.error("Expected an Ed25519 signature")
    release = dict(version=version, url=url, sha256=digest, size=size)
    with args.output.open("x", encoding="utf-8") as f:
        json.dump(dict(release=release, signature=signature.hex()), f, indent=2)

if __name__=="__main__":
    main()
