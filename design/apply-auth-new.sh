#!/usr/bin/env bash
# Installs the Ely.by auth broker on the new VPS. Usage: apply-auth-new.sh ID [--env-from-stdin]
# With --env-from-stdin the credentials file is (re)written from standard input.
set -euo pipefail

id="${1:?deployment id required}"
[[ "$id" =~ ^[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$ ]]
[[ "$(id -u)" -eq 0 ]]
base=/opt/chilllauncher-auth
archive="/tmp/chilllauncher-auth-$id.tar"
stage="$base/.staging-$id"
release="$base/releases/$id"
current="$base/current"
unit=/etc/systemd/system/chilllauncher-auth.service
env_file=/etc/chilllauncher-auth.env
caddy=/etc/caddy/Caddyfile
unit_backup="/tmp/chilllauncher-auth-unit-$id.bak"
env_backup="/tmp/chilllauncher-auth-env-$id.bak"
caddy_backup="/tmp/chilllauncher-auth-caddy-$id.bak"
caddy_candidate="/tmp/chilllauncher-auth-caddy-$id.next"
env_candidate="/tmp/chilllauncher-auth-env-$id.next"
old_target=''
had_unit=0
had_env=0
env_changed=0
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
    if (( env_changed )); then
      if (( had_env )); then cp -p -- "$env_backup" "$env_file"; else rm -f -- "$env_file"; fi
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
      systemctl restart chilllauncher-auth
    elif (( switched )); then
      systemctl disable --now chilllauncher-auth >/dev/null 2>&1 || true
      rm -f -- "$unit"
      systemctl daemon-reload
    fi
    echo 'Auth deployment failed; previous configuration restored.' >&2
  fi
  rm -f -- "$caddy_candidate" "$env_candidate" "$env_backup" "$archive"
}
trap rollback EXIT

test -f "$archive"
test -f "$caddy"
test -x /usr/local/bin/node
[[ "$(/usr/local/bin/node -p 'Number(process.versions.node.split(".")[0])')" -ge 20 ]]
if [[ -e "$release" || -e "$stage" ]]; then
  echo 'Deployment id already exists' >&2
  exit 1
fi
if [[ -e "$current" && ! -L "$current" ]]; then
  echo 'Current service path is not a symlink' >&2
  exit 1
fi
if ss -ltn 'sport = :8787' | grep -q LISTEN && ! systemctl is-active --quiet chilllauncher-auth; then
  echo 'Port 8787 is taken by another program' >&2
  exit 1
fi

if [[ "${2:-}" == '--env-from-stdin' ]]; then
  (umask 077; tr -d '\r' | sed '1s/^\xEF\xBB\xBF//' >"$env_candidate")
  for key in ELYBY_CLIENT_ID ELYBY_CLIENT_SECRET; do
    grep -Eq "^$key=[A-Za-z0-9._~-]+$" "$env_candidate" || { echo "Credentials lack $key" >&2; exit 1; }
  done
  grep -Fxq 'PUBLIC_BASE_URL=https://auth.chillpaiper.ru' "$env_candidate"
  grep -Fxq 'PORT=8787' "$env_candidate"
  [[ "$(grep -Evc '^(ELYBY_CLIENT_ID|ELYBY_CLIENT_SECRET|PUBLIC_BASE_URL|PORT)=' "$env_candidate")" -eq 0 ]]
elif [[ ! -s "$env_file" ]]; then
  echo "$env_file is missing; deploy once with credentials" >&2
  exit 1
fi

mkdir -p -- "$base/releases" "$stage"
tar -xf "$archive" -C "$stage" --no-same-owner --no-same-permissions
(cd "$stage" && sha256sum --status -c SHA256SUMS)
for item in package.json server.mjs server.test.mjs brand-mark.png \
  deploy/Caddyfile deploy/chilllauncher-auth.service; do
  test -s "$stage/$item"
done
(cd "$stage" && /usr/local/bin/node --test server.test.mjs >/dev/null)
revision=$(grep -oP "SERVICE_REVISION = '\K[^']+" "$stage/server.mjs")

# Replace only the managed auth block. Other domains share Caddy.
if grep -Fq 'auth.chillpaiper.ru' "$caddy"; then
  if [[ "$(grep -c '^# BEGIN CHILLLAUNCHER AUTH$' "$caddy")" -ne 1 ]] || \
      [[ "$(grep -c '^# END CHILLLAUNCHER AUTH$' "$caddy")" -ne 1 ]]; then
    echo 'Auth domain has an unmanaged Caddy block; refusing to replace it.' >&2
    exit 1
  fi
  awk '
    /^# BEGIN CHILLLAUNCHER AUTH$/ { skip = 1; next }
    /^# END CHILLLAUNCHER AUTH$/ { skip = 0; next }
    !skip { print }
    END { if (skip) exit 1 }
  ' "$caddy" >"$caddy_candidate"
else
  cp -- "$caddy" "$caddy_candidate"
fi
{ printf '\n# BEGIN CHILLLAUNCHER AUTH\n'; cat "$stage/deploy/Caddyfile"; printf '# END CHILLLAUNCHER AUTH\n'; } >>"$caddy_candidate"
caddy validate --config "$caddy_candidate" --adapter caddyfile

if [[ -L "$current" ]]; then old_target=$(readlink -- "$current"); fi
if [[ -f "$unit" ]]; then
  had_unit=1
  cp -p -- "$unit" "$unit_backup"
fi
cp -p -- "$caddy" "$caddy_backup"

if ! getent group chilllauncher-auth >/dev/null; then groupadd --system chilllauncher-auth; fi
if ! id -u chilllauncher-auth >/dev/null 2>&1; then
  useradd --system --gid chilllauncher-auth --home-dir /nonexistent \
    --shell /usr/sbin/nologin chilllauncher-auth
fi
if [[ -f "$env_candidate" ]]; then
  if [[ -f "$env_file" ]]; then had_env=1; cp -p -- "$env_file" "$env_backup"; fi
  env_changed=1
  install -m 600 -o root -g root "$env_candidate" "$env_file"
fi
mv -- "$stage" "$release"
chown -R root:root "$release"
chmod -R u=rwX,go=rX "$release"
ln -s -- "$release" "$base/.next-$id"
mv -Tf -- "$base/.next-$id" "$current"
switched=1

install -m 644 "$release/deploy/chilllauncher-auth.service" "$unit"
systemctl daemon-reload
systemctl enable chilllauncher-auth >/dev/null
systemctl restart chilllauncher-auth
install -m 644 "$caddy_candidate" "$caddy"
caddy validate --config "$caddy"
systemctl reload caddy

ready=0
for attempt in {1..30}; do
  if curl --fail --silent --max-time 3 'http://127.0.0.1:8787/health' | grep -Fq "\"revision\":\"$revision\""; then
    ready=1
    break
  fi
  sleep 1
done
if (( ready == 0 )); then
  journalctl -u chilllauncher-auth --no-pager -n 25 >&2 || true
  exit 1
fi
systemctl is-active --quiet chilllauncher-auth
systemctl is-active --quiet caddy
systemctl is-active --quiet chilllauncher-rooms
committed=1
rm -f -- "$caddy_backup" "$unit_backup"
printf 'Auth broker %s running on 127.0.0.1:8787\n' "$revision"
printf 'Release: %s (previous: %s)\n' "$release" "${old_target:-none}"
