# Вход Ely.by через браузер

## Обновление сервиса

Сервис работает на VPS `194.48.143.155`. Обновление: `powershell -ExecutionPolicy Bypass -File design/deploy-auth-new.ps1 -Deploy`. Скрипт загружает файлы в новую папку `/opt/chilllauncher-auth/releases/<id>`, прогоняет тесты на сервере, переключает `current`, ставит unit и блок Caddy. При любой ошибке возвращает прежнее состояние. Секрет Ely.by уже лежит в `/etc/chilllauncher-auth.env`. Чтобы заменить его, перед запуском задайте `CHILL_ELYBY_CLIENT_ID` и `CHILL_ELYBY_CLIENT_SECRET`. Проверка снаружи: `design/deploy-auth-new.ps1 -VerifyLive`.

Ниже описана исходная ручная установка, для справки.

## Если браузер пишет «Не удалось войти»

1. Обновите сервис скриптом выше.
2. Если нужен только перезапуск: `sudo systemctl restart chilllauncher-auth`.
3. Откройте `https://auth.chillpaiper.ru/health`. В ответе должны быть `"ok":true` и `"revision":"2026-09-24-brand-refresh"`. Затем проверьте главную страницу домена и оформление результата входа. Если `revision` отсутствует или отличается, старая версия всё ещё запущена.
4. Только после проверки версии повторите вход. Страница теперь покажет конкретную безопасную причину ошибки. Если потребуется журнал: `sudo journalctl -u chilllauncher-auth -n 30 --no-pager`. Не пересылайте полный URL callback, код авторизации, токены или Client Secret.


Этот сервис один раз разворачивает владелец ChillLauncher. Обычному пользователю нужны только кнопка «Войти через браузер» в лаунчере и учётная запись Ely.by. Клиентский секрет Ely.by хранится на сервере, не в установщике и не на компьютере пользователя.

## Что нужно владельцу проекта

1. Направить DNS-запись `A` для `auth.chillpaiper.ru` на VPS.
2. [Зарегистрировать приложение Ely.by](https://account.ely.by/dev/applications) с типом **Website** и точным Redirect URI `https://auth.chillpaiper.ru/v1/elyby/callback`. Потребуются `clientId` и `clientSecret`. Не добавляйте секрет в Git или в сообщения.
3. На VPS установить Node.js 20 или новее и HTTPS reverse proxy (Caddy или Nginx). Сервис слушает только `127.0.0.1:8787`; наружу должен быть открыт только HTTPS на `auth.chillpaiper.ru`.
4. Скопировать эту папку на VPS, например в `/opt/chilllauncher-auth`, и создать вне Git файл `/etc/chilllauncher-auth.env` с содержимым:

   ```sh
   ELYBY_CLIENT_ID=значение_из_elyby
   ELYBY_CLIENT_SECRET=значение_из_elyby
   PUBLIC_BASE_URL=https://auth.chillpaiper.ru
   PORT=8787
   ```

   Ограничить доступ к файлу: `chmod 600 /etc/chilllauncher-auth.env` и назначить владельцем пользователя, от которого запущен сервис.

5. Установить [chilllauncher-auth.service](deploy/chilllauncher-auth.service) как systemd unit. При другом пути к Node.js или папке сервиса поправить `ExecStart` и `WorkingDirectory`; создать системного пользователя `chilllauncher-auth` и дать ему доступ на чтение файла окружения. Затем выполнить `systemctl daemon-reload`, `systemctl enable --now chilllauncher-auth`.
6. Настроить HTTPS proxy. Для Caddy использовать [Caddyfile](deploy/Caddyfile). Если VPS уже обслуживает Nginx, добавить [nginx.conf](deploy/nginx.conf) как конфигурацию виртуального хоста и получить TLS-сертификат обычным способом для этого сервера.
7. Проверить `https://auth.chillpaiper.ru/health`: ответ должен быть `{"ok":true}`. Затем проверить вход реальным аккаунтом Ely.by в лаунчере.

Секрет уходит только от сервера к Ely.by при обмене кода и обновлении токена. На сервере нет базы аккаунтов: незавершённые сеансы входа хранятся в памяти до пяти минут, а готовый токен отдаётся лаунчеру один раз по случайному ключу опроса. Перезапуск сервиса сбрасывает только незавершённые входы. Блокируйте прямой доступ к порту `8787` извне.

Для сборки тестового лаунчера на другом домене можно задать `CHILL_AUTH_SERVICE_URL` во время компиляции Rust. В обычной сборке используется `https://auth.chillpaiper.ru`; пользователю ничего настраивать не нужно.

## Локальная проверка

`node --test server.test.mjs` запускает интеграционный тест с имитацией Ely.by. Реальный вход требует зарегистрированного приложения и доступного HTTPS-сервиса.

Протокол и требуемые OAuth-права описаны в [официальной документации Ely.by](https://docs.ely.by/en/oauth.html). Сервис запрашивает `account_info`, `offline_access` и `minecraft_server_session`.
