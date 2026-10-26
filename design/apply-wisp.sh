#!/usr/bin/env bash
# Installs or updates the GUST/WISP download relay on the VPS. Usage: apply-wisp.sh ID
# The archive holds wisp-server, Caddyfile, chilllauncher-wisp.service and SHA256SUMS.
set -euo pipefail

id="${1:?deployment id required}"
[[ "$id" =~ ^[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$ ]]
[[ "$(id -u)" -eq 0 ]]
base=/opt/chilllauncher-wisp
archive="/tmp/chilllauncher-wisp-$id.tar"
stage="$base/.staging-$id"
release="$base/releases/$id"
current="$base/current"
unit=/etc/systemd/system/chilllauncher-wisp.service
caddy=/etc/caddy/Caddyfile
unit_backup="/tmp/chilllauncher-wisp-unit-$id.bak"
caddy_backup="/tmp/chilllauncher-wisp-caddy-$id.bak"
caddy_candidate="/tmp/chilllauncher-wisp-caddy-$id.next"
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
      systemctl restart chilllauncher-wisp
    elif (( switched )); then
      systemctl disable --now chilllauncher-wisp >/dev/null 2>&1 || true
      rm -f -- "$unit"
      systemctl daemon-reload
    fi
    rm -rf -- "$stage"
    echo 'WISP relay deployment failed; previous configuration restored.' >&2
  fi
  rm -f -- "$caddy_candidate" "$archive" "$unit_backup" "$caddy_backup"
}
trap rollback EXIT

test -f "$archive"
test -f "$caddy"
if [[ -e "$release" || -e "$stage" ]]; then
  echo 'Deployment id already exists' >&2
  exit 1
fi
if [[ -e "$current" && ! -L "$current" ]]; then
  echo 'Current service path is not a symlink' >&2
  exit 1
fi
if ss -ltn 'sport = :9090' | grep -q LISTEN && ! systemctl is-active --quiet chilllauncher-wisp; then
  echo 'Port 9090 is taken by another program' >&2
  exit 1
fi
# The root disk is small; the binary needs a few MB, keep a margin for logs.
[[ "$(df --output=avail -k / | tail -1)" -gt 204800 ]] || { echo 'Less than 200 MB free on /' >&2; exit 1; }

mkdir -p -- "$base/releases" "$stage"
tar -xf "$archive" -C "$stage" --no-same-owner --no-same-permissions
(cd "$stage" && sha256sum --status -c SHA256SUMS)
for item in wisp-server Caddyfile chilllauncher-wisp.service; do test -s "$stage/$item"; done
chmod 755 "$stage/wisp-server"

# Replace only the managed relay block. Other domains share Caddy.
if grep -Fq 'wisp.chillpaiper.ru' "$caddy"; then
  if [[ "$(grep -c '^# BEGIN CHILLLAUNCHER WISP$' "$caddy")" -ne 1 ]] || \
      [[ "$(grep -c '^# END CHILLLAUNCHER WISP$' "$caddy")" -ne 1 ]]; then
    echo 'Relay domain has an unmanaged Caddy block; refusing to replace it.' >&2
    exit 1
  fi
  awk '
    /^# BEGIN CHILLLAUNCHER WISP$/ { skip = 1; next }
    /^# END CHILLLAUNCHER WISP$/ { skip = 0; next }
    !skip { print }
    END { if (skip) exit 1 }
  ' "$caddy" >"$caddy_candidate"
else
  cp -- "$caddy" "$caddy_candidate"
fi
{ printf '\n# BEGIN CHILLLAUNCHER WISP\n'; cat "$stage/Caddyfile"; printf '# END CHILLLAUNCHER WISP\n'; } >>"$caddy_candidate"
caddy validate --config "$caddy_candidate" --adapter caddyfile

if [[ -L "$current" ]]; then old_target=$(readlink -- "$current"); fi
if [[ -f "$unit" ]]; then
  had_unit=1
  cp -p -- "$unit" "$unit_backup"
fi
cp -p -- "$caddy" "$caddy_backup"

mv -- "$stage" "$release"
chown -R root:root "$release"
chmod -R u=rwX,go=rX "$release"
ln -s -- "$release" "$base/.next-$id"
mv -Tf -- "$base/.next-$id" "$current"
switched=1

install -m 644 "$release/chilllauncher-wisp.service" "$unit"
systemctl daemon-reload
systemctl enable chilllauncher-wisp >/dev/null
systemctl restart chilllauncher-wisp
install -m 644 "$caddy_candidate" "$caddy"
caddy validate --config "$caddy"
systemctl reload caddy

ready=0
for attempt in {1..20}; do
  if curl --fail --silent --max-time 3 'http://127.0.0.1:9090/health' | grep -Fq '"protocol":"wisp/1"'; then
    ready=1
    break
  fi
  sleep 1
done
if (( ready == 0 )); then
  journalctl -u chilllauncher-wisp --no-pager -n 25 >&2 || true
  exit 1
fi
systemctl is-active --quiet chilllauncher-wisp
systemctl is-active --quiet caddy
committed=1

# Keep the current release and two previous ones.
find "$base/releases" -mindepth 1 -maxdepth 1 -type d -printf '%f\n' | sort | head -n -3 |
  while read -r old; do
    [[ "$base/releases/$old" == "$(readlink -- "$current")" ]] || rm -rf -- "${base:?}/releases/$old"
  done
printf 'WISP relay running on 127.0.0.1:9090\n'
printf 'Release: %s (previous: %s)\n' "$release" "${old_target:-none}"
