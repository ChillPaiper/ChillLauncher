#!/usr/bin/env bash
set -euo pipefail
id="${1:?Deployment id required}"
[[ "$id" =~ ^[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$ ]] || exit 2
stage="/tmp/chilllauncher-vpn-update-$id"
[[ -d "$stage" && ! -L "$stage" ]] || exit 2
cd -- "$stage"
sha256sum -c manifest.sha256
unit=/etc/systemd/system/chilllauncher-vpn.service
backup="$unit.before-$id"
cp -p -- "$unit" "$backup"
release="/opt/chilllauncher-network/releases/$id"
install -d -m 755 "$release"
install -m 755 vpn-server "$release/vpn-server"
python3 - "$unit" "$release/vpn-server" <<'PY'
import pathlib,re,sys
p=pathlib.Path(sys.argv[1])
text,n=re.subn(r'(?m)^ExecStart=/opt/chilllauncher-network/releases/[^ /]+/vpn-server .*$',
              'ExecStart='+sys.argv[2]+' --listen=127.0.0.1:9089 --udp=:3480 --udp-host=194.48.143.155',p.read_text())
if n!=1: raise SystemExit('Unexpected VPN unit')
p.write_text(text)
PY
systemctl daemon-reload
if ! systemctl restart chilllauncher-vpn || ! curl --fail --silent --show-error --retry 4 --retry-connrefused --retry-delay 1 http://127.0.0.1:9089/vpn/v1/health; then
    cp -p -- "$backup" "$unit"
    systemctl daemon-reload
    systemctl restart chilllauncher-vpn
    exit 1
fi
printf '\nVPN coordinator updated: %s\n' "$id"
