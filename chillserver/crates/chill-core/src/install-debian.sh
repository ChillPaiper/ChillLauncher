#!/bin/sh
# The caller supplies one optional sudo password line, then a binary Debian package.
set -eu
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C
umask 077
IFS= read -r password
upload=$(mktemp -d)
trap 'rm -f -- "$upload/chillserver.deb"; rmdir -- "$upload"' EXIT
cat > "$upload/chillserver.deb"
[ -d /run/systemd/system ] && [ "$(dpkg --print-architecture)" = amd64 ] || exit 41
# Stage a root-owned copy and validate it before invoking apt. No shell values
# from the launcher or SSH profile are interpolated into this script.
install='
set -eu
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C DEBIAN_FRONTEND=noninteractive
umask 077
exec </dev/null
dir=$(mktemp -d)
cleanup(){ rm -f -- "$dir/package.deb"; rmdir -- "$dir"; }
trap cleanup EXIT
install -m 600 "$1" "$dir/package.deb"
cd "$dir"
[ "$(sha256sum package.deb | cut -d" " -f1)" = "$2" ] || exit 43
[ "$(dpkg-deb -f package.deb Package)" = chillserver ] || exit 43
old=$(dpkg-query -W -f="\${Version}" chillserver 2>/dev/null || true)
new=$(dpkg-deb -f package.deb Version)
if [ -n "$old" ] && dpkg --compare-versions "$old" gt "$new"; then exit 44; fi
if systemctl is-active --quiet chillserver.service; then
    worlds=$(/usr/bin/chillctl --json list) || exit 45
    printf "%s\n" "$worlds" | python3 -Ic "import sys,json; a=json.load(sys.stdin)[\"result\"]; sys.exit(any(s[\"state\"]!=\"stopped\" for s in a))" || exit 45
fi
apt-get -y --no-remove --no-install-recommends install ./package.deb >&2 || exit 46
/usr/bin/chillctl setup --operator "$3" >&2 || exit 47
printf "CHILL_INSTALLED\n"
'
user=$(id -un)
set -- /bin/sh -c "$install" chillsetup "$upload/chillserver.deb" "$1" "$user"
if [ "$(id -u)" = 0 ]; then
    "$@"
else
    command -v sudo >/dev/null || exit 42
    rc=0
    if [ -n "$password" ]; then
        printf '%s\n' "$password" | sudo -k -S -p '' -- "$@" || rc=$?
    else
        sudo -n -- "$@" || rc=$?
    fi
    [ "$rc" != 1 ] || exit 42
    exit "$rc"
fi
