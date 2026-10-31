#!/usr/bin/env bash
set -euo pipefail

id="${1:?deployment id required}"
[[ "$id" =~ ^[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$ ]]
[[ "$(id -u)" -eq 0 ]]

base=/var/www/chilllauncher-download
archive="/tmp/chilllauncher-download-new-$id.tar"
incoming="$base/.staging-$id"
release="$base/releases/$id"
current="$base/current"
config=/etc/caddy/Caddyfile
backup="/etc/caddy/Caddyfile.before-download-new-$id"
candidate="/etc/caddy/Caddyfile.next-download-new-$id"
old_target=''
switched=0
config_changed=0
committed=0

rollback() {
  code=$?
  if (( code != 0 && committed == 0 )); then
    set +e
    if (( switched )); then
      if [[ -n "$old_target" ]]; then
        ln -s -- "$old_target" "$base/.rollback-link-$id"
        mv -Tf -- "$base/.rollback-link-$id" "$current"
      else
        rm -f -- "$current"
      fi
    fi
    if (( config_changed )); then cp -p -- "$backup" "$config"; fi
    if (( switched || config_changed )); then
      caddy validate --config "$config" && systemctl reload caddy
      echo 'Download site migration failed; previous Caddy config and active site restored.' >&2
    fi
  fi
  rm -f -- "$candidate"
}
trap rollback EXIT

test -f "$archive"
test -f "$config"
systemctl is-active --quiet caddy
systemctl is-active --quiet chilllauncher-rooms
grep -Fq 'rooms.chillpaiper.ru' "$config"
curl --fail --silent --max-time 5 'http://127.0.0.1:8788/rooms/health' | grep -Fq '"ok":true'
curl --fail --silent --max-time 5 \
  --resolve 'rooms.chillpaiper.ru:443:127.0.0.1' \
  'https://rooms.chillpaiper.ru/rooms/health' | grep -Fq '"ok":true'
if [[ -e "$current" && ! -L "$current" ]]; then
  echo 'Existing download current path is not a symlink; refusing to replace it.' >&2
  exit 1
fi
if [[ -e "$release" || -e "$incoming" ]]; then
  echo 'Deployment id already exists; refusing to overwrite it.' >&2
  exit 1
fi

mkdir -p -- "$base/releases" "$incoming"
# Reuse verified immutable files before extraction. This avoids a full second
# copy of every old installer at the peak of the deployment's disk use.
python3 - "$current" "$incoming" "$archive" <<'PY'
import hashlib,os,pathlib,re,sys,tarfile
old=pathlib.Path(sys.argv[1]).resolve() if pathlib.Path(sys.argv[1]).is_symlink() else None
new=pathlib.Path(sys.argv[2]).resolve()
def digest(p):
    h=hashlib.sha256()
    with p.open('rb') as f:
        for block in iter(lambda:f.read(1048576),b''): h.update(block)
    return h.digest()
with tarfile.open(sys.argv[3], 'r:') as archive:
    members=archive.getmembers()
    entries={}
    for member in members:
        name=pathlib.PurePosixPath(member.name)
        if name.is_absolute() or '..' in name.parts or not (member.isfile() or member.isdir()):
            raise SystemExit('Unsafe site archive member')
        key=str(name)
        if member.isfile():
            if key in entries: raise SystemExit('Duplicate site archive member')
            entries[key]=member
    manifest=entries.get('SHA256SUMS')
    if manifest is None or manifest.size > 65536: raise SystemExit('Missing or oversized manifest')
    expected={}
    for line in archive.extractfile(manifest).read().decode('utf-8').splitlines():
        match=re.fullmatch(r'([a-f0-9]{64})  (.+)',line)
        if not match or match[2] in expected: raise SystemExit('Invalid site checksum manifest')
        name=pathlib.PurePosixPath(match[2])
        if name.is_absolute() or '..' in name.parts or str(name)!=match[2]: raise SystemExit('Unsafe manifest path')
        expected[match[2]]=bytes.fromhex(match[1])
    if set(entries) - (set(expected) | {'SHA256SUMS'}): raise SystemExit('Archive/manifest mismatch')
    reused=written=0
    for name in [*expected, 'SHA256SUMS']:
        member=entries.get(name)
        dest=new.joinpath(*pathlib.PurePosixPath(name).parts)
        dest.parent.mkdir(parents=True,exist_ok=True)
        source=old/name if old else None
        if source and source.is_file() and not source.is_symlink() and name in expected and (member is None or source.stat().st_size==member.size) and digest(source)==expected[name]:
            os.link(source,dest); reused+=source.stat().st_size
            continue
        if member is None: raise SystemExit('Previous immutable file is unavailable or changed: '+name)
        actual=hashlib.sha256()
        with archive.extractfile(member) as stream, dest.open('xb') as output:
            for block in iter(lambda:stream.read(1048576),b''):
                output.write(block); actual.update(block)
        if name in expected and actual.digest()!=expected[name]: raise SystemExit('Site file checksum mismatch')
        written+=member.size
    print(f'Site staging: {reused} bytes reused, {written} bytes written')
PY
(cd "$incoming" && sha256sum --status -c SHA256SUMS)
test -s "$incoming/index.html"
test -s "$incoming/downloads.js"
test -s "$incoming/downloads.css"
test -s "$incoming/release-1.9.1/ChillLauncher-1.9.1-linux-amd64.deb"
test -s "$incoming/release-1.9.1/ChillLauncher-1.9.1-linux-x86_64.AppImage"
test -s "$incoming/release-1.9.1/ChillLauncher-1.9.1-linux-x86_64.pkg.tar.zst"
test -s "$incoming/release-1.9.1/INSTALL-LINUX.md"
test -s "$incoming/release-1.9.1/ChillLauncher.exe"
test -s "$incoming/release-1.9.1/ChillLauncher-Setup-1.9.1.exe"
[[ "$(cat "$incoming/deployment-id.txt")" == "$id" ]]
for theme in autumn halloween winter new-year spring summer; do
  test -s "$incoming/themes/v1/$theme.json"
done
for theme in autumn halloween winter new-year; do
  test -s "$incoming/themes/v1/$theme.png"
done
find "$incoming" -type d -exec chmod 755 {} +
find "$incoming" -type f -exec chmod 644 {} +

if grep -Fq 'download.chillpaiper.ru' "$config"; then
  if [[ "$(grep -Ec '^# BEGIN CHILLLAUNCHER DOWNLOAD SITE( NEW VPS)?$' "$config")" -ne 1 ]] || \
      [[ "$(grep -Ec '^# END CHILLLAUNCHER DOWNLOAD SITE( NEW VPS)?$' "$config")" -ne 1 ]] || \
      [[ "$(grep -Fc 'download.chillpaiper.ru {' "$config")" -ne 1 ]] || \
      ! grep -Fq 'root * /var/www/chilllauncher-download/current' "$config"; then
    echo 'Download domain has an unexpected or unmanaged Caddy block; refusing to alter it.' >&2
    exit 1
  fi
  # Adopt the previous managed download block while preserving every other route.
  awk '
    /^# BEGIN CHILLLAUNCHER DOWNLOAD SITE( NEW VPS)?$/ { skip = 1; next }
    /^# END CHILLLAUNCHER DOWNLOAD SITE( NEW VPS)?$/ { skip = 0; next }
    !skip { print }
    END { if (skip) exit 1 }
  ' "$config" >"$candidate"
else
  cp -- "$config" "$candidate"
fi
cat >>"$candidate" <<'CADDY'

# BEGIN CHILLLAUNCHER DOWNLOAD SITE NEW VPS
download.chillpaiper.ru {
    encode zstd gzip
    root * /var/www/chilllauncher-download/current
    reverse_proxy /mirror/v1/* 127.0.0.1:9088
    @downloads path /release-*/*.exe
    header @downloads Content-Disposition attachment
    @deployment_marker path /deployment-id.txt
    header @deployment_marker Cache-Control no-store
    @theme_manifests path /themes/v2/*.json
    header @theme_manifests Cache-Control no-store
    @launcher_manifest path /launcher/latest.json
    header @launcher_manifest Cache-Control no-store
    file_server
}
# END CHILLLAUNCHER DOWNLOAD SITE NEW VPS
CADDY

if ! grep -Fq 'http://127.0.0.1:9087 {' "$candidate"; then
  cat >>"$candidate" <<'CADDY'
# Local-only check while public DNS still points to the previous origin.
http://127.0.0.1:9087 {
    bind 127.0.0.1
    root * /var/www/chilllauncher-download/current
    file_server
}
CADDY
fi
caddy validate --config "$candidate" --adapter caddyfile
if ! cmp -s -- "$config" "$candidate"; then
  cp -p -- "$config" "$backup"
  config_changed=1
  install -m 644 -- "$candidate" "$config"
fi

if [[ -L "$current" ]]; then old_target=$(readlink -- "$current"); fi
mv -- "$incoming" "$release"
ln -s -- "$release" "$base/.next-link-$id"
mv -Tf -- "$base/.next-link-$id" "$current"
switched=1

caddy validate --config "$config"
systemctl reload caddy

ready=0
for attempt in {1..30}; do
  if [[ "$(curl --fail --silent --max-time 5 'http://127.0.0.1:9087/deployment-id.txt')" == "$id" ]] && \
      curl --fail --silent --max-time 5 'http://127.0.0.1:9087/' -o /dev/null && \
      curl --fail --silent --max-time 5 --head \
        'http://127.0.0.1:9087/release-1.9.1/ChillLauncher-Setup-1.9.1.exe' -o /dev/null && \
      curl --fail --silent --max-time 5 --head \
        'http://127.0.0.1:9087/themes/v1/autumn.json' -o /dev/null && \
      curl --fail --silent --max-time 5 --head \
        'http://127.0.0.1:9087/themes/v1/autumn.png' -o /dev/null && \
      curl --fail --silent --max-time 5 \
        --resolve 'rooms.chillpaiper.ru:443:127.0.0.1' \
        'https://rooms.chillpaiper.ru/rooms/health' | grep -Fq '"ok":true'; then
    ready=1
    break
  fi
  sleep 2
done
if (( ready == 0 )); then
  journalctl -u caddy --no-pager -n 25 >&2 || true
  exit 1
fi
systemctl is-active --quiet caddy
systemctl is-active --quiet chilllauncher-rooms
curl --fail --silent --max-time 5 --head \
  'http://127.0.0.1:9087/release-1.9.1/ChillLauncher.exe' -o /dev/null
for theme in autumn halloween winter new-year spring summer; do
  curl --fail --silent --max-time 5 --head \
    "http://127.0.0.1:9087/themes/v1/$theme.json" -o /dev/null
  curl --fail --silent --max-time 5 --head \
    "http://127.0.0.1:9087/themes/v2/$theme.json" -o /dev/null
  curl --fail --silent --max-time 5 --head \
    "http://127.0.0.1:9087/themes/v2/$theme.png" -o /dev/null
done
for theme in autumn halloween winter new-year; do
  curl --fail --silent --max-time 5 --head \
    "http://127.0.0.1:9087/themes/v1/$theme.png" -o /dev/null
done

curl --fail --silent --max-time 5 --head "http://127.0.0.1:9087/release-1.9.1/ChillLauncher-1.9.1-linux-amd64.deb" -o /dev/null
curl --fail --silent --max-time 5 --head "http://127.0.0.1:9087/release-1.9.1/ChillLauncher-1.9.1-linux-x86_64.AppImage" -o /dev/null
curl --fail --silent --max-time 5 --head "http://127.0.0.1:9087/release-1.9.1/ChillLauncher-1.9.1-linux-x86_64.pkg.tar.zst" -o /dev/null
curl --fail --silent --max-time 5 --head "http://127.0.0.1:9087/release-1.9.1/INSTALL-LINUX.md" -o /dev/null

committed=1
rm -f -- "$archive"
printf 'Download site staged on new VPS: %s\n' "$release"
printf 'Deployment id for DNS cutover verification: %s\n' "$id"
printf 'Rooms service remained healthy. Previous site: %s\n' "${old_target:-none}"
if (( config_changed )); then printf 'Caddy backup: %s\n' "$backup"; fi
