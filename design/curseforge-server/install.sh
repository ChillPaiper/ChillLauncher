#!/bin/bash
# ChillLauncher: Caddy terminates HTTPS. The CurseForge handler listens on loopback only.
set +x
set -Eeuo pipefail
umask 077
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C.UTF-8
unset api_key
host=download.chillpaiper.ru
service=cl-curseforge
cfg=/etc/cl-curseforge
bin=/usr/local/lib/cl-curseforge
setup=/usr/local/sbin/cl-curseforge-setup
units=/etc/systemd/system
caddyfile=/etc/caddy/Caddyfile
site=/etc/caddy/cl-curseforge.caddy
unit=$units/$service.service
server_ip=194.87.126.203
previous_ip=194.48.143.155
commit=4a624aad26e4b2b5895527b87bf41e0306b70bdb
digest=ca08d3e6e70ad82fd8fbb0ab5dbc916714541bd3864a1d60c859e58e7af54cd8

message() { printf '\n== %s\n' "$*"; }
die() { printf '\nОшибка. %s\n' "$*" >&2; exit 1; }

check_platform() {
    (( EUID == 0 )) || die 'Запустите установщик через sudo или от root.'
    # shellcheck disable=SC1091
    . /etc/os-release
    case "$ID" in
        debian) [[ $VERSION_ID == 13* ]] || die 'Нужен Debian 13.' ;;
        ubuntu) dpkg --compare-versions "$VERSION_ID" ge 22.04 || die 'Нужна Ubuntu 22.04 или новее.' ;;
        *) die 'Поддерживаются Debian 13 и Ubuntu от 22.04.' ;;
    esac
    [[ -d /run/systemd/system ]] || die 'Нужен сервер с работающим systemd.'
    message "$PRETTY_NAME · $host · HTTPS 443"
}

check_ports() {
    local port pid line sockets owner
    for port in 80 443 9088; do
        sockets=$(ss -H -ltnp "sport = :$port") || die "Не удалось проверить TCP $port."
        [[ -n $sockets ]] || continue
        owner=caddy.service
        if [[ $port == 9088 ]]; then owner=$service.service; fi
        pid=$(systemctl show -p MainPID --value "$owner" 2>/dev/null || true)
        while IFS= read -r line; do
            if [[ $pid =~ ^[1-9][0-9]*$ && $line == *"pid=$pid,"* ]]; then continue; fi
            die "TCP $port занят другой программой. Она оставлена как есть. Проверьте sudo ss -ltnp"
        done <<< "$sockets"
    done
}

install_packages() (
    umask 022
    export DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=l
    local -a apt=(apt-get -o Acquire::Retries=2 -o DPkg::Lock::Timeout=120)
    "${apt[@]}" update
    "${apt[@]}" install -y --no-install-recommends ca-certificates curl jq iproute2 golang-go
    check_ports
    if ! command -v caddy >/dev/null; then
        # Some Ubuntu releases do not include Caddy in the enabled APT repositories.
        if ! apt-cache show caddy >/dev/null 2>&1; then
            local base=https://dl.cloudsmith.io/public/caddy/stable
            local ring=/usr/share/keyrings/caddy-stable-archive-keyring.gpg
            local list=/etc/apt/sources.list.d/caddy-stable.list
            [[ ! -e $ring && ! -e $list ]] || die 'Проверьте существующий репозиторий Caddy в APT.'
            "${apt[@]}" install -y --no-install-recommends gpg
            curl -q --proto '=https' --proto-redir '=https' -fsSL --max-time 60 "$base/gpg.key" |
                gpg --batch --dearmor -o "$work/caddy.gpg"
            install -m 644 "$work/caddy.gpg" "$ring"
            printf 'deb [signed-by=%s] %s/deb/debian any-version main\n' "$ring" "$base" > "$list"
            "${apt[@]}" update
        fi
        "${apt[@]}" install -y --no-install-recommends caddy
    fi
    [[ -f $caddyfile && ! -L $caddyfile ]] || die "Нужен обычный файл $caddyfile."
    systemctl cat caddy.service >/dev/null || die 'Служба caddy.service не найдена.'
    check_ports
)

fetch_build() {
    message 'Скачиваю обработчик CurseForge из ChillLauncher и сверяю SHA-256'
    curl -q --proto '=https' -fsS --connect-timeout 15 --max-time 90 --retry 2 \
        "https://raw.githubusercontent.com/ChillPaiper/ChillLauncher/$commit/mirror-service/curseforge.go" \
        -o "$work/curseforge.go"
    (cd "$work" && printf '%s  curseforge.go\n' "$digest" | sha256sum --check -)
    cat > "$work/gateway.go" <<'GO'
package main

import (
	"log"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"
)

func gateway(cf *curseForge) http.Handler {
	const host = "download.chillpaiper.ru"
	slots := make(chan struct{}, 48)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !strings.EqualFold(strings.TrimSuffix(r.Host, ":443"), host) || !strings.HasPrefix(r.URL.Path, cfPrefix) {
			http.NotFound(w, r)
			return
		}
		select {
		case slots <- struct{}{}:
			defer func() { <-slots }()
		default:
			http.Error(w, "busy", http.StatusTooManyRequests)
			return
		}
		cf.serve(w, r)
	})
}

func main() {
	dir := os.Getenv("CREDENTIALS_DIRECTORY")
	if dir == "" {
		log.Fatal("missing systemd credentials")
	}
	cf := newCurseForge(filepath.Join(dir, "curseforge.key"))
	if cf.key() == "" {
		log.Fatal("missing CurseForge key")
	}
	server := &http.Server{
		Addr:              "127.0.0.1:9088",
		Handler:           gateway(cf),
		ReadHeaderTimeout: 10 * time.Second,
		ReadTimeout:       30 * time.Second,
		IdleTimeout:       60 * time.Second,
		WriteTimeout:      15 * time.Minute,
		MaxHeaderBytes:    32768,
	}
	log.Fatal(server.ListenAndServe())
}
GO
    message 'Собираю сервис CurseForge. На маленьком VPS это может занять несколько минут'
    (cd "$work" && GOENV=off GOTOOLCHAIN=local GO111MODULE=off CGO_ENABLED=0 GOMAXPROCS=2 \
        GOCACHE="$work/cache" go build -trimpath -ldflags='-s -w' -o gateway gateway.go curseforge.go)
}

# Read the key from the TTY and pass the header to curl over stdin.
read_key() {
    local api_key code
    local -a request=(-q -sS --connect-timeout 12 --max-time 40 --proto '=https' --noproxy '*' -H @-)
    message 'Вставьте API-ключ CurseForge. Символы при вводе скрыты'
    [[ ! -s $cfg/curseforge.key ]] || echo 'Нажмите Enter, чтобы оставить прежний ключ.'
    while true; do
        IFS= read -r -s -p 'CurseForge API key > ' api_key </dev/tty || die 'Ввод прерван.'
        printf '\n'
        if [[ -z $api_key && -s $cfg/curseforge.key ]]; then
            api_key=$(<"$cfg/curseforge.key")
        fi
        if [[ -z $api_key || ${#api_key} -gt 4096 || $api_key =~ [^[:graph:]] ]]; then
            echo 'Нужен ключ одной строкой, без пробелов.'
            continue
        fi
        code=$(printf 'x-api-key: %s\n' "$api_key" | curl "${request[@]}" -H 'Accept: application/json' \
            -w '%{http_code}' -o "$work/search.json" \
            'https://api.curseforge.com/v1/mods/search?gameId=432&classId=6&pageSize=1&searchFilter=sodium') ||
            die 'Сервер не смог подключиться к api.curseforge.com.'
        case "$code" in
            200) jq -e '.data | type == "array"' "$work/search.json" >/dev/null || die 'Неожиданный ответ CurseForge.'
                 break ;;
            401|403) echo "CurseForge отклонил ключ (HTTP $code). Проверьте ключ и права доступа. Для выхода нажмите Ctrl+C." ;;
            *) die "Ошибка CurseForge (HTTP $code). Прежний ключ сохранён, если он был." ;;
        esac
    done
    printf '%s' "$api_key" > "$work/curseforge.key"
    unset api_key
}

write_config() {
    cat > "$work/$service.service" <<EOF
[Unit]
Description=ChillLauncher CurseForge gateway
After=network.target

[Service]
DynamicUser=yes
ExecStart=$bin/gateway
LoadCredential=curseforge.key:$cfg/curseforge.key
CapabilityBoundingSet=
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
RestrictSUIDSGID=yes
UMask=0077
Restart=on-failure
RestartSec=5s

[Install]
WantedBy=multi-user.target
EOF
    cat > "$work/site" <<EOF
# Managed by cl-curseforge-setup
$host {
	handle /mirror/v1/curseforge/* {
		reverse_proxy 127.0.0.1:9088
	}

	handle {
		reverse_proxy https://$previous_ip {
			header_up Host $host
			transport http {
				tls_server_name $host
			}
		}
	}
}

# Pass through HTTP-01 challenges for the old server when Caddy is
# not solving a challenge of its own.
http://$host {
	handle /.well-known/acme-challenge/* {
		reverse_proxy $previous_ip:80 {
			header_up Host $host
		}
	}

	handle {
		redir https://$host{uri} 308
	}
}
EOF
    if [[ -f $site ]] && ! grep -Fxq '# Managed by cl-curseforge-setup' "$site"; then
        die "Файл $site уже используется. Он оставлен без изменений."
    fi
    if grep -Fq "$host" "$caddyfile"; then
        die "В $caddyfile уже настроен $host. Существующий сайт оставлен без изменений."
    fi
    # Keep any other virtual hosts. Only omit the welcome page on a fresh install.
    if [[ $fresh_caddy == yes ]]; then
        printf 'import %s\n' "$site" > "$work/Caddyfile"
    else
        cp "$caddyfile" "$work/Caddyfile"
        if ! grep -Fxq "import $site" "$work/Caddyfile"; then
            printf '\nimport %s\n' "$site" >> "$work/Caddyfile"
        fi
    fi
}

replace() {
    local from=$1 to=$2 permissions=$3
    install -m "$permissions" "$from" "$to.new"
    mv -fT "$to.new" "$to"
}

save_state() {
    local f name
    install -d -m 700 "$work/backup"
    for f in "${managed_files[@]}"; do
        if [[ -f $f ]]; then
            cp -p "$f" "$work/backup/${f##*/}"
        fi
    done
    for name in "$service" caddy; do
        if systemctl is-active --quiet "$name.service"; then touch "$work/$name.running"; fi
        if systemctl is-enabled --quiet "$name.service" 2>/dev/null; then touch "$work/$name.enabled"; fi
    done
    rollback=yes
}

cleanup() {
    local result=$? f old name
    set +e
    if [[ $rollback == yes ]]; then
        message 'Восстанавливаю прежние файлы сервиса и Caddy'
        for name in "$service" caddy; do
            [[ -f $work/$name.running ]] || systemctl stop "$name.service" 2>/dev/null
            [[ -f $work/$name.enabled ]] || systemctl disable "$name.service" 2>/dev/null
        done
        for f in "${managed_files[@]}"; do
            old="$work/backup/${f##*/}"
            if [[ -f $old ]]; then
                cp -p "$old" "$f.rollback" && mv -fT "$f.rollback" "$f"
            else
                rm -f -- "$f"
            fi
            rm -f -- "$f.new"
        done
        systemctl daemon-reload
        [[ ! -f $work/$service.running ]] || systemctl restart "$service.service"
        [[ ! -f $work/caddy.running ]] || systemctl reload caddy.service
    fi
    rm -rf -- "$work"
    exit "$result"
}

local_check() {
    local url="http://127.0.0.1:9088/mirror/v1/curseforge"
    local -a req=(-q --noproxy '*' -H "Host: $host" --connect-timeout 2 --max-time 45 -fsS)
    for _ in {1..10}; do
        if curl "${req[@]}" "$url/status" 2>/dev/null | jq -e '.available == true' >/dev/null; then
            curl "${req[@]}" "$url/mods/search?classId=6&searchFilter=sodium&modLoaderType=4" |
                jq -e '.data | type == "array"' >/dev/null
            return
        fi
        sleep 1
    done
    return 1
}

check_manifest() {
    local ip=$1
    curl -q --noproxy '*' --resolve "$host:443:$ip" --connect-timeout 6 --max-time 15 -fsS \
        "https://$host/launcher/latest.json" | jq -e '.version and .url and .sha256' >/dev/null
}

install_gateway() {
    write_config
    check_ports
    save_state
    install -d -m 755 "$bin"
    if [[ ! -d /usr/local/sbin ]]; then install -d -m 755 /usr/local/sbin; fi
    replace "$work/gateway" "$bin/gateway" 755
    replace "$work/curseforge.key" "$cfg/curseforge.key" 600
    replace "$0" "$setup" 700
    replace "$work/$service.service" "$unit" 644
    systemctl daemon-reload
    systemctl enable "$service.service"
    systemctl restart "$service.service"
    message 'Проверяю локальный поиск модов'
    if ! local_check; then
        journalctl -u "$service.service" --no-pager -n 8 >&2 || true
        die 'Сервис не ответил на запрос поиска.'
    fi

    message 'Настраиваю Caddy'
    replace "$work/site" "$site" 644
    if ! cmp -s "$work/Caddyfile" "$caddyfile"; then
        cp -p "$caddyfile" "$caddyfile.new"
        cat "$work/Caddyfile" > "$caddyfile.new"
        mv -fT "$caddyfile.new" "$caddyfile"
    fi
    caddy validate --config "$caddyfile" --adapter caddyfile
    if command -v ufw >/dev/null && grep -q '^Status: active' <<< "$(LC_ALL=C ufw status)"; then
        ufw allow 80/tcp
        ufw allow 443/tcp
    fi
    systemctl enable caddy.service
    if systemctl is-active --quiet caddy.service; then
        systemctl reload caddy.service
    else
        systemctl start caddy.service
    fi

    # Keep Caddy running while DNS changes propagate, so automatic HTTPS can retry.
    rollback=no
    echo "Настроено. Для смены ключа выполните sudo $setup"
    local address dns_ready=no
    while read -r address _; do
        if [[ $address == "$server_ip" ]]; then dns_ready=yes; fi
    done < <(getent ahostsv4 "$host")
    if [[ $dns_ready != yes ]]; then
        echo "DNS пока не указывает на $server_ip. Добавьте в Cloudflare A download → $server_ip (DNS only)."
        echo 'После обновления DNS Caddy повторит выпуск сертификата автоматически.'
        exit 10
    fi
    message 'Жду сертификат Caddy и проверяю HTTPS'
    local -a req=(-q --noproxy '*' --resolve "$host:443:127.0.0.1" --connect-timeout 3 --max-time 8 -fsS)
    for _ in {1..40}; do
        if curl "${req[@]}" "https://$host/mirror/v1/curseforge/status" 2>/dev/null |
                jq -e '.available == true' >/dev/null; then
            message 'CurseForge доступен через Caddy'
            if check_manifest 127.0.0.1; then
                echo 'Маршрут обновлений CL тоже работает.'
            else
                echo "Внимание! Обновления не ответили через Caddy. Проверьте прежний сервер $previous_ip и его сертификат."
            fi
            return 0
        fi
        sleep 3
    done
    echo 'HTTPS пока не подтверждён. Проверьте DNS, порты 80 и 443 и sudo journalctl -u caddy -n 30'
    exit 10
}

main() {
    check_platform
    exec 9>/run/cl-curseforge.lock
    flock -n 9 || die 'Установщик уже работает.'
    [[ -t 0 ]] || die 'Нужен интерактивный терминал SSH с параметром -t.'
    if [[ ! -f $cfg/managed ]]; then
        for f in "$cfg" "$bin" "$setup" "$unit" "$site"; do
            [[ ! -e $f ]] || die "Файл или папка $f уже используется."
        done
    fi
    if command -v ss >/dev/null; then check_ports; fi
    fresh_caddy=no
    if [[ ! -e $caddyfile ]] && ! command -v caddy >/dev/null; then fresh_caddy=yes; fi
    work=$(mktemp -d /var/tmp/cl-curseforge.XXXXXXXX)
    rollback=no
    managed_files=("$bin/gateway" "$cfg/curseforge.key" "$unit" "$setup" "$site" "$caddyfile")
    trap cleanup EXIT
    trap 'exit 130' INT TERM HUP
    message 'Устанавливаю Caddy и зависимости из APT'
    install_packages
    install -d -m 700 "$cfg"
    touch "$cfg/managed"
    message "Проверяю доступ к обновлениям CL на $previous_ip"
    if ! check_manifest "$previous_ip"; then
        echo "Внимание! Прежний сервер $previous_ip не отдал манифест. До восстановления связи обновления могут быть недоступны."
    fi
    fetch_build
    read_key
    install_gateway
}

main "$@"
