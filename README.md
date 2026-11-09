# ChillLauncher

Лаунчер Minecraft Java для Windows 10/11 x64 и Linux x86_64. Текущая версия: **1.9.4**.

**Скачать:** [последний релиз](https://github.com/ChillPaiper/ChillLauncher/releases/latest). Для Windows есть установщик `ChillLauncher-Setup-*.exe` и переносная версия `ChillLauncher.exe`. Для Linux есть `.deb` (Debian, Ubuntu, Astra), `.pkg.tar.zst` (Arch, Manjaro, EndeavourOS) и AppImage; подробности в [инструкции для Linux](design/linux/INSTALL-LINUX.md).

## Возможности

- Любые версии Minecraft с Fabric, Forge, NeoForge и OptiFine там, где они есть для этой версии.
- Аккаунты Microsoft, Ely.by и офлайн. Скин аккаунта в 3D на главном экране и статистика игры.
- Моды, шейдеры, ресурспаки, карты, модпаки и плагины из Modrinth и CurseForge. Ключ CurseForge хранится только на сервере.
- Сборки: своя версия, загрузчик и набор модов под отдельным именем.
- Комнаты: игра по сети с друзьями по шестизначному коду. Встроенный помощник на Go создаёт виртуальную сеть `10.10.0.0/28`, сначала пробует прямое зашифрованное соединение, а если не выходит, идёт через зашифрованный ретранслятор.
- Локальные серверы Minecraft со своей консолью.
- Оформление: свои цвета, шрифт и фоновая картинка с размытием. Можно сделать и свой главный экран на HTML, CSS и JavaScript: лаунчер даёт подробно расписанный шаблон, а страница работает в песочнице.
- Русский и английский интерфейс. Лаунчер проверяет обновления при запуске и ставит их сам.

## Сборка из исходников

Понадобятся Node.js, Rust, Go 1.24+, Python 3.12, Windows C++ Build Tools и всё, что нужно Tauri 2 под Windows (WebView2). Пути к инструментам ищет `design/toolchain.ps1`: сначала в `PATH`, потом в папке из `CHILL_TOOLS`.

```powershell
npm ci
& .\design\build-release-194.ps1      # Go-помощник, лаунчер, удаление и установщик для Windows
python design/verify-release-194.py   # проверяет вложенные файлы, пишет SHA256SUMS и latest.json
```

Linux-пакеты собирает GitHub Actions (`.github/workflows/linux-release.yml`): deb и AppImage на Ubuntu 22.04, затем Arch-пакет в официальном контейнере Arch.

Тесты:

```powershell
node --test src/js/*.test.js                       # интерфейс
cargo test --manifest-path src-tauri/Cargo.toml    # бэкенд
go test ./...                                      # в vpn-service/ и mirror-service/
node --test server.test.mjs                        # в auth-service/ и rooms-service/
```

## Устройство репозитория

| Папка | Что там |
| --- | --- |
| `src/` | Интерфейс лаунчера: HTML, CSS и JavaScript-модули без фреймворка и сборщика |
| `src-tauri/` | Бэкенд на Rust (Tauri 2) |
| `installer/`, `uninstaller/`, `setup-common/` | Свой установщик и удаление для Windows |
| `vpn-service/` | Go-помощник для комнат и сервер-координатор |
| `mirror-service/` | Шлюз на сервере для CurseForge |
| `auth-service/` | Сервер входа через Ely.by (секрет приложения хранится только на сервере) |
| `rooms-service/` | Старый сервер сигналов комнат, оставлен для старых версий |
| `download-site-beta/` | Исходники старого сайта загрузки и файл обновления `launcher/latest.json` |
| `design/` | Скрипты сборки, проверки, релиза и деплоя, исходники логотипа и анимаций |

## Разработчики

- **ChillPaiper** — автор и владелец проекта.
- **Claude** (Anthropic) — писал код вместе с автором.

## Лицензия

Код распространяется под [GPL-3.0](LICENSE). Шрифты Tektur и Onest выпущены под SIL Open Font License (файлы `OFL-*.txt` рядом со шрифтами), skinview3d под MIT, Wintun под своей лицензией (`vpn-service/adapter/WINTUN-LICENSE.txt`).

ChillLauncher не связан с Mojang и Microsoft. Minecraft является товарным знаком Mojang AB.
