#!/usr/bin/env bash
set -euo pipefail
id="${1:?Deployment id required}"
[[ "$id" =~ ^[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$ ]] || exit 2
stage="/tmp/chilllauncher-drive-update-$id"
[[ -d "$stage" && ! -L "$stage" ]] || exit 2
cd -- "$stage"
sha256sum -c manifest.sha256
for name in chilllauncher-mirror chilllauncher-drive-prewarm chilllauncher-drive-http; do
  cp -p -- "/etc/systemd/system/$name.service" "/etc/systemd/system/$name.service.before-$id"
done
committed=0
rollback() {
  status=$?
  if (( committed == 0 )); then
    for name in chilllauncher-mirror chilllauncher-drive-prewarm chilllauncher-drive-http; do
      cp -p -- "/etc/systemd/system/$name.service.before-$id" "/etc/systemd/system/$name.service"
    done
    systemctl daemon-reload
    systemctl restart chilllauncher-mirror
    systemctl start --no-block chilllauncher-drive-prewarm
    printf 'Gateway update failed; previous service configuration restored.\n' >&2
  fi
  exit "$status"
}
trap rollback EXIT
systemctl stop chilllauncher-drive-prewarm
install -m 755 mirror "/opt/chilllauncher-drive/mirror-$id"
python3 - "$id" <<'PY'
import pathlib,re,sys
ident=sys.argv[1]
for name in ['chilllauncher-mirror','chilllauncher-drive-prewarm']:
    p=pathlib.Path('/etc/systemd/system/'+name+'.service')
    text=p.read_text()
    changed,n=re.subn(r'(?m)^ExecStart=/opt/chilllauncher-drive/mirror-[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8} ',
                     'ExecStart=/opt/chilllauncher-drive/mirror-'+ident+' ',text)
    if n!=1: raise SystemExit('Unexpected unit: '+name)
    pathlib.Path(str(p)+'.before-'+ident).write_text(text)
    if name=='chilllauncher-drive-prewarm':
        changed=changed.replace('After=network-online.target\n',
                                'After=network-online.target chilllauncher-drive-http.service\n')
        changed=changed.replace('Wants=network-online.target\n',
                                'Wants=network-online.target chilllauncher-drive-http.service\n')
        if 'Restart=on-failure' not in changed:
            changed += 'Restart=on-failure\nRestartSec=300\n[Install]\nWantedBy=multi-user.target\n'
    p.write_text(changed)
p=pathlib.Path('/etc/systemd/system/chilllauncher-drive-http.service')
text=p.read_text()
if '--buffer-size=' not in text:
    text=text.replace('--poll-interval=0 ', '--poll-interval=0 --buffer-size=1M --vfs-read-chunk-size=16M ')
if '--tpslimit=' not in text:
    text=text.replace('--log-level=ERROR', '--tpslimit=8 --tpslimit-burst=2 --log-level=ERROR')
p.write_text(text)
PY
systemctl daemon-reload
if ! cmp -s /etc/systemd/system/chilllauncher-drive-http.service "/etc/systemd/system/chilllauncher-drive-http.service.before-$id"; then
  systemctl restart chilllauncher-drive-http
fi
systemctl restart chilllauncher-mirror
systemctl is-active chilllauncher-drive-http chilllauncher-mirror
ready=0
for attempt in {1..8}; do
  if curl --noproxy '*' --fail --silent --show-error --max-time 5 'http://127.0.0.1:9088/mirror/v1/health' |
      python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["ok"] and d["version"] == "1.7.2"'; then
    ready=1
    break
  fi
  sleep 2
done
(( ready == 1 ))
systemctl enable chilllauncher-drive-prewarm
systemctl start --no-block chilllauncher-drive-prewarm
committed=1
printf '\nDrive gateway updated: %s\n' "$id"
