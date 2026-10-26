#!/usr/bin/env bash
set -euo pipefail

id="${1:?deployment id required}"
[[ "$id" =~ ^[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$ ]]
[[ "$(id -u)" -eq 0 ]]
base=/opt/chilllauncher-rooms
archive="/tmp/chilllauncher-rooms-signal-$id.tar"
stage="$base/.staging-$id"
release="$base/releases/$id"
current="$base/current"
unit=/etc/systemd/system/chilllauncher-rooms.service
caddy=/etc/caddy/Caddyfile
unit_backup="/tmp/chilllauncher-rooms-unit-$id.bak"
caddy_backup="/tmp/chilllauncher-rooms-caddy-$id.bak"
caddy_candidate="/tmp/chilllauncher-rooms-caddy-$id.next"
old_target=''
had_unit=0
switched=0
committed=0

rollback() {
  code=$?
  if (( code != 0 && committed == 0 )); then
    set +e
    if [[ -f "$caddy_backup" ]]; then
      cp -p -- "$caddy_backup" "$caddy"
      caddy validate --config "$caddy" && systemctl reload caddy
    fi
    if (( switched )); then
      if [[ -n "$old_target" ]]; then
        ln -s -- "$old_target" "$base/.rollback-$id"
        mv -Tf -- "$base/.rollback-$id" "$current"
      else
        rm -f -- "$current"
      fi
    fi
    if (( had_unit )); then
      cp -p -- "$unit_backup" "$unit"
      systemctl daemon-reload
      systemctl restart chilllauncher-rooms
    else
      systemctl disable --now chilllauncher-rooms >/dev/null 2>&1 || true
      rm -f -- "$unit"
      systemctl daemon-reload
    fi
    echo 'Room signaling deployment failed; previous configuration restored.' >&2
  fi
  rm -f -- "$caddy_candidate"
}
trap rollback EXIT

test -f "$archive"
test -f "$caddy"
test -x /usr/local/bin/node
test -x /usr/local/bin/npm
[[ "$(/usr/local/bin/node -p 'Number(process.versions.node.split(".")[0])')" -ge 24 ]]
if [[ -e "$release" || -e "$stage" ]]; then
  echo 'Deployment id already exists' >&2
  exit 1
fi
if [[ -e "$current" && ! -L "$current" ]]; then
  echo 'Current service path is not a symlink' >&2
  exit 1
fi

mkdir -p -- "$base/releases" "$stage"
tar -xf "$archive" -C "$stage" --no-same-owner --no-same-permissions
(cd "$stage" && sha256sum --status -c SHA256SUMS)
for item in package.json package-lock.json server.mjs server.test.mjs \
  deploy/Caddyfile.new-vps deploy/chilllauncher-rooms-signal.service; do
  test -s "$stage/$item"
done
(cd "$stage" && /usr/local/bin/npm ci --omit=dev --ignore-scripts --no-audit --no-fund \
  && /usr/local/bin/npm test)

# Replace only the rooms route. The download site and other domains share Caddy.
if grep -Fq 'rooms.chillpaiper.ru' "$caddy"; then
  if [[ "$(grep -Ec '^[[:space:]]*rooms\.chillpaiper\.ru[[:space:]]*\{[[:space:]]*$' "$caddy")" -ne 1 ]]; then
    echo 'Rooms domain has an unexpected Caddy block; refusing to replace it.' >&2
    exit 1
  fi
  awk '
    /^[[:space:]]*rooms\.chillpaiper\.ru[[:space:]]*\{[[:space:]]*$/ { skip = 1 }
    skip {
      line = $0
      sub(/#.*/, "", line)
      depth += gsub(/\{/, "{", line) - gsub(/\}/, "}", line)
      if (depth < 0) exit 1
      if (depth == 0) skip = 0
      next
    }
    { print }
    END { if (skip || depth != 0) exit 1 }
  ' "$caddy" >"$caddy_candidate"
else
  cp -- "$caddy" "$caddy_candidate"
fi
printf '\n' >>"$caddy_candidate"
cat "$stage/deploy/Caddyfile.new-vps" >>"$caddy_candidate"
caddy validate --config "$caddy_candidate" --adapter caddyfile

if [[ -L "$current" ]]; then old_target=$(readlink -- "$current"); fi
if [[ -f "$unit" ]]; then
  had_unit=1
  cp -p -- "$unit" "$unit_backup"
fi
cp -p -- "$caddy" "$caddy_backup"

if ! getent group chilllauncher-rooms >/dev/null; then groupadd --system chilllauncher-rooms; fi
if ! id -u chilllauncher-rooms >/dev/null 2>&1; then
  useradd --system --gid chilllauncher-rooms --home-dir /nonexistent \
    --shell /usr/sbin/nologin chilllauncher-rooms
fi
mv -- "$stage" "$release"
chown -R chilllauncher-rooms:chilllauncher-rooms "$release"
ln -s -- "$release" "$base/.next-$id"
mv -Tf -- "$base/.next-$id" "$current"
switched=1

install -m 644 "$release/deploy/chilllauncher-rooms-signal.service" "$unit"
systemctl daemon-reload
systemctl enable chilllauncher-rooms >/dev/null
systemctl restart chilllauncher-rooms
install -m 644 "$caddy_candidate" "$caddy"
caddy validate --config "$caddy"
systemctl reload caddy

ready=0
for attempt in {1..60}; do
  if curl --fail --silent --max-time 3 'http://127.0.0.1:8788/rooms/health' | grep -Fq '"ok":true' \
    && curl --fail --silent --max-time 3 \
      --resolve 'rooms.chillpaiper.ru:443:127.0.0.1' \
      'https://rooms.chillpaiper.ru/rooms/health' | grep -Fq '"ok":true'; then
    ready=1
    break
  fi
  sleep 2
done
if (( ready == 0 )); then
  journalctl -u chilllauncher-rooms --no-pager -n 25 >&2 || true
  journalctl -u caddy --no-pager -n 25 >&2 || true
  exit 1
fi
systemctl is-active --quiet chilllauncher-rooms
systemctl is-active --quiet caddy
committed=1
printf 'Room signaling ready at wss://rooms.chillpaiper.ru/rooms\n'
printf 'Release: %s\n' "$release"
