#!/usr/bin/env bash
set -euo pipefail

[[ "$(id -u)" -eq 0 ]]
version=24.21.0
archive="node-v${version}-linux-x64.tar.xz"
target="/opt/chilllauncher-node/node-v${version}-linux-x64"
if [[ ! -x "$target/bin/node" ]]; then
  source="/tmp/chill-${archive}"
  if [[ ! -f "$source" ]]; then
    staging=$(mktemp -d /tmp/chilllauncher-node.XXXXXXXX)
    trap 'rm -rf -- "$staging"' EXIT
    source="$staging/$archive"
    curl --fail --location --silent --show-error \
      "https://nodejs.org/dist/v${version}/${archive}" -o "$source"
  fi
  printf '%s  %s\n' \
    'fd8e59d5a511510f6a298afb548f18c7d2b1be404d8b4a27d94fbe49f56cb2d6' \
    "$source" | sha256sum --check --status
  install -d -m 755 /opt/chilllauncher-node
  tar -xJf "$source" -C /opt/chilllauncher-node
fi
ln -sfn -- "$target/bin/node" /usr/local/bin/node
ln -sfn -- "$target/bin/npm" /usr/local/bin/npm
/usr/local/bin/node --version
/usr/local/bin/npm --version
