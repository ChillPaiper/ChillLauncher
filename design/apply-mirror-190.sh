#!/usr/bin/env bash
# Installs the mirror gateway (CurseForge proxy on 127.0.0.1:9088, behind Caddy's /mirror/v1/*).
# Usage: apply-mirror-190.sh <deployment-id> [with-key]
# "with-key" reads the CurseForge key from stdin. It is never passed on the command line or written to the repo.
set -euo pipefail
id="${1:?Deployment id required}"
[[ "$id" =~ ^[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$ ]] || exit 2
stage="/tmp/chilllauncher-mirror-$id"
[[ -d "$stage" && ! -L "$stage" ]] || exit 2
cd -- "$stage"
sha256sum -c manifest.sha256

if ! id -u chilllauncher-drive >/dev/null 2>&1; then
  useradd --system --no-create-home --shell /usr/sbin/nologin chilllauncher-drive
fi
install -d -m 755 /opt/chilllauncher-drive
install -d -m 700 -o chilllauncher-drive -g chilllauncher-drive /var/lib/chilllauncher-drive
install -d -m 750 -o chilllauncher-drive -g chilllauncher-drive /var/cache/chilllauncher-mirror

key_file=/var/lib/chilllauncher-drive/curseforge.key
if [[ "${2:-}" == "with-key" ]]; then
  umask 077
  # Windows pipes add a byte-order mark and CR; Go's TrimSpace keeps the BOM, so strip both here.
  sed '1s/^\xEF\xBB\xBF//' | tr -d '\r\n' > "$key_file.next"
  if [[ ! -s "$key_file.next" ]]; then
    rm -f -- "$key_file.next"
    echo 'CurseForge key missing on stdin' >&2
    exit 2
  fi
  chown chilllauncher-drive:chilllauncher-drive "$key_file.next"
  chmod 600 "$key_file.next"
  mv -f -- "$key_file.next" "$key_file"
fi
[[ -s "$key_file" ]] || { echo 'CurseForge key is not installed on the server' >&2; exit 2; }

install -m 755 mirror "/opt/chilllauncher-drive/mirror-$id"
cat > /etc/systemd/system/chilllauncher-mirror.service <<UNIT
[Unit]
Description=ChillLauncher mirror gateway (CurseForge proxy)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=chilllauncher-drive
Group=chilllauncher-drive
WorkingDirectory=/var/cache/chilllauncher-mirror
ExecStart=/opt/chilllauncher-drive/mirror-$id -listen=127.0.0.1:9088 -cache=/var/cache/chilllauncher-mirror -cache-bytes=1073741824 -curseforge-key-file=$key_file
Restart=on-failure
RestartSec=5
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/cache/chilllauncher-mirror
MemoryMax=512M
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable chilllauncher-mirror >/dev/null 2>&1
systemctl restart chilllauncher-mirror
systemctl is-active chilllauncher-mirror

ready=0
for attempt in {1..10}; do
  if curl --noproxy '*' --fail --silent --show-error --max-time 5 'http://127.0.0.1:9088/mirror/v1/health' |
      python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["ok"]'; then
    ready=1
    break
  fi
  sleep 2
done
(( ready == 1 )) || { journalctl -u chilllauncher-mirror -n 20 --no-pager >&2; exit 1; }
rm -rf -- "$stage"
printf '\nMirror gateway installed: %s\n' "$id"
