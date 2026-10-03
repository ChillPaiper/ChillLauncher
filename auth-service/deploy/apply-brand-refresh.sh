#!/usr/bin/env bash
set -euo pipefail

cd /opt/chilllauncher-auth
test -f server.mjs
test -f server.next.mjs
test -f brand-mark.next.png
node --check server.next.mjs

backup_dir="/opt/chilllauncher-auth/backup-$(date -u +%Y%m%d-%H%M%S)"
mkdir "$backup_dir"
cp -p server.mjs "$backup_dir/server.mjs"
if [ -f brand-mark.png ]; then cp -p brand-mark.png "$backup_dir/brand-mark.png"; fi

restore_on_error() {
  code=$?
  if [ "$code" -ne 0 ]; then
    cp -p "$backup_dir/server.mjs" server.mjs
    if [ -f "$backup_dir/brand-mark.png" ]; then
      cp -p "$backup_dir/brand-mark.png" brand-mark.png
    else
      rm -f brand-mark.png
    fi
    systemctl restart chilllauncher-auth || true
    echo "Deployment failed; previous service restored" >&2
  fi
}
trap restore_on_error EXIT

mv -f server.next.mjs server.mjs
mv -f brand-mark.next.png brand-mark.png
chmod 644 server.mjs brand-mark.png

systemctl restart chilllauncher-auth
healthy=0
for attempt in {1..10}; do
  if curl --fail --silent http://127.0.0.1:8787/health |
      node -e 'let s="";process.stdin.on("data",c=>s+=c).on("end",()=>{try{const h=JSON.parse(s);if(!h.ok||h.revision!=="2026-09-24-brand-refresh")process.exit(1)}catch{process.exit(1)}})' ; then
    healthy=1
    break
  fi
  sleep 1
done
test "$healthy" -eq 1
trap - EXIT
echo "Auth brand refresh deployed. Backup: $backup_dir"
