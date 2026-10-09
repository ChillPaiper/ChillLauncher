#!/usr/bin/env bash
set -euo pipefail
# https://hub.docker.com/_/archlinux — official Arch base-devel image.
version=$(node -p "JSON.parse(require('fs').readFileSync('package.json')).version")
docker run --rm --network none \
  --env "CHILL_VERSION=$version" \
  --volume "$PWD/release-$version:/packages" \
  archlinux:base-devel-20261004.0.606936 bash -euc '
    useradd --create-home builder
    mkdir /build
    cp /packages/PKGBUILD "/packages/ChillLauncher-$CHILL_VERSION-linux-amd64.deb" /build/
    chown -R builder:builder /build
    su -s /bin/bash builder -c "cd /build && PKGEXT=.pkg.tar.zst makepkg --nodeps --nocheck --noconfirm"
    package="/build/chilllauncher-bin-$CHILL_VERSION-1-x86_64.pkg.tar.zst"
    pacman --query --info --file "$package"
    cp "$package" "/packages/ChillLauncher-$CHILL_VERSION-linux-x86_64.pkg.tar.zst"
  '
