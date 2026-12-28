# ChillLauncher · CurseForge и Caddy

## Запуск

1. Распакуйте ZIP и дважды нажмите `Install.cmd`. Укажите логин SSH для `194.87.126.203` и введите пароль. Нужен root или пользователь с sudo. При необходимости sudo отдельно запросит пароль.
2. Установщик проверит доступность прежнего сервера обновлений `194.48.143.155`. Если появилась ошибка, проверьте доступность этого сервера до смены DNS. Обновления и загрузчики всё ещё зависят от него.
3. Вставьте ключ CurseForge без кавычек, когда увидите `CurseForge API key`. Символы скрыты. При повторном запуске Enter сохраняет текущий ключ.
4. В Cloudflare в зоне `chillpaiper.ru` измените A-запись `download` на `194.87.126.203`. Выберите [DNS only](https://developers.cloudflare.com/dns/proxy-status/) (серое облако). Убедитесь, что у `download` нет другой A или AAAA, направляющей запросы на прежний сервер. Остальные поддомены оставьте как есть.
5. Проверьте доступность TCP 80 и 443 в панели VPS. При активном UFW установщик разрешает оба порта. [Caddy получает и продлевает сертификат автоматически](https://caddyserver.com/docs/automatic-https/).

Домен можно переключить и заранее. Пока DNS обновляется, окно может показать предупреждение. Службы продолжат работать, Caddy повторит попытку. Для проверки с ПК после обновления DNS выполните в PowerShell

```powershell
curl.exe --noproxy "*" --resolve download.chillpaiper.ru:443:194.87.126.203 https://download.chillpaiper.ru/mirror/v1/curseforge/status
curl.exe --noproxy "*" --resolve download.chillpaiper.ru:443:194.87.126.203 https://download.chillpaiper.ru/launcher/latest.json
```

Первый запрос должен вернуть `{"available":true}`, второй — JSON с версией лаунчера. Установщик дополнительно запускает поиск модов с сервера и с ПК.

## Маршруты

Caddy читает `/etc/caddy/cl-curseforge.caddy` через import в `/etc/caddy/Caddyfile`.

| Путь на download.chillpaiper.ru | Куда идёт запрос |
| --- | --- |
| `/mirror/v1/curseforge/*` | Локальный сервис на `127.0.0.1:9088` с сохранением пути и параметров |
| Остальные HTTPS-запросы, включая `/launcher/latest.json`, `/release-*/` и `/mirror/v1/loaders` | `https://194.48.143.155` с именем `download.chillpaiper.ru` в Host и TLS SNI |

Для HTTPS на прежнем сервере по-прежнему нужен действующий сертификат домена. Запросы HTTP-01 для продления на прежнем сервере передаются на его порт 80, когда сам Caddy их не обрабатывает. Прочие запросы по HTTP перенаправляются на HTTPS.

## Обслуживание

Поддерживаются Debian 13 и Ubuntu от 22.04 с systemd. Установщик использует APT и [исходный обработчик CL](https://github.com/ChillPaiper/ChillLauncher/blob/22ffbbd27d3016308a32cb6871e35ab1ef3ea00a/mirror-service/curseforge.go) с проверкой SHA-256. Ключ хранится в `/etc/cl-curseforge/curseforge.key` с правами 0600. Сервис получает его через systemd. При конфликте портов или существующей настройке домена установщик останавливается.

Для установки непосредственно с сервера скопируйте туда `install.sh` и выполните `sudo bash install.sh`. Для замены ключа после установки используйте `sudo /usr/local/sbin/cl-curseforge-setup`.

```bash
sudo systemctl status cl-curseforge caddy
sudo journalctl -u cl-curseforge -u caddy -n 40 --no-pager
```
