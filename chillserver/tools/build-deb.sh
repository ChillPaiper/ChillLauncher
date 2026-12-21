#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
rustup target add x86_64-unknown-linux-musl
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
export CARGO_TARGET_DIR="$PWD/target"
cargo build --release --locked --target x86_64-unknown-linux-musl
mkdir -p dist
(
  cd ../vpn-service
  CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -trimpath -buildvcs=false -ldflags '-s -w' -o ../chillserver/dist/chill-rooms-host ./cmd/chill-rooms-host
)
python3 tools/package.py --deb-only
