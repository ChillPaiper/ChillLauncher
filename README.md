# ChillLauncher

Лаунчер Minecraft Java для Windows 10/11 x64 и Linux x86_64. Версия **1.10.2** включает [ChillServer 1.0.0](chillserver/README.md).

**Сайт загрузки:** [download.chillpaiper.ru](https://download.chillpaiper.ru/) · **Скачать:** [последний релиз](https://github.com/ChillPaiper/ChillLauncher/releases/latest). Для Windows есть установщик `ChillLauncher-Setup-*.exe` и переносная версия `ChillLauncher.exe`. Для Linux есть `.deb` (Debian, Ubuntu, Astra), `.pkg.tar.zst` (Arch, Manjaro, EndeavourOS) и AppImage; подробности в [инструкции для Linux](design/linux/INSTALL-LINUX.md).

## Возможности

- Любые версии Minecraft с Fabric, Forge, NeoForge и OptiFine там, где они есть для этой версии.
- Аккаунты Microsoft, Ely.by и офлайн. Скин аккаунта в 3D на главном экране и статистика игры.
- Моды, шейдеры, ресурспаки, карты, модпаки и плагины из Modrinth и CurseForge. Ключ CurseForge хранится только на сервере.
- Сборки: своя версия, загрузчик и набор модов под отдельным именем.
- Комнаты для игры с друзьями и вход на ChillServer по коду. У них отдельные виртуальные сети `10.10.0.0/28` и `10.100.10.0/24`. Координатор помогает установить соединение, игровой трафик идёт напрямую.
- Раздел «Сервер» для установки ChillServer на Debian, управления мирами по SSH, работы с файлами, терминалом, плагинами и копиями. В «Каталоге» можно скачать `logs/latest.log`.
- Групповая установка ресурсов из каталогов, выбор числа ядер для своего сервера и отдельные настройки доступа.
- Локальные серверы Minecraft со своей консолью.
- Ползунок памяти учитывает объём ОЗУ компьютера. Rust рассчитывает доступный максимум и варианты быстрого выбора.
- В разделе «Оформление» доступны девять градиентов для ника и снег. Оба эффекта по умолчанию выключены. В конце страницы можно сохранить несколько оформлений вместе с картинкой и шрифтом.
- Свои цвета, шрифт и фоновая картинка с размытием. Можно сделать и свой главный экран на HTML, CSS и JavaScript: лаунчер даёт подробно расписанный шаблон, а страница работает в песочнице.
- Русский и английский интерфейс. Лаунчер проверяет обновления при запуске и ставит их сам.

## Сборка из исходников

Для Windows x64 установи Node.js с npm, Rust MSVC, Go 1.24+, Windows C++ Build Tools и WebView2. Запусти из корня проекта в PowerShell.

```powershell
npm ci
npm run tauri -- build --no-bundle
```

Готовый лаунчер будет в `src-tauri/target/release/craft-launcher.exe`. Для запуска во время разработки после установки зависимостей подходит `npm run tauri -- dev`. Cargo собирает сетевого помощника из `vpn-service` автоматически. Для сборки с установщиком ChillServer сначала собери пакет по [инструкции](chillserver/README.md) или возьми его из того же релиза. Укажи абсолютный путь в `CHILL_DEB_PATH` и SHA-256 файла в `CHILL_DEB_SHA256` перед запуском Cargo. Готовые сборки уже включают пакет.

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
| `chillserver/` | Служба Debian, chillctl и общий модуль управления |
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

## English Overview

ChillLauncher is an open-source Minecraft Java launcher built with Tauri 2 (Rust) and vanilla JS for Windows 10/11 x64 and Linux x86_64 (`.deb`, `.pkg.tar.zst`, AppImage). It supports Vanilla, Fabric, Forge, NeoForge, and OptiFine, Modrinth/CurseForge mods and modpacks, Microsoft/Ely.by/offline accounts, 3D skin preview, custom themes, direct peer-to-peer rooms, and ChillServer dedicated hosting on Debian. Download the latest release at [download.chillpaiper.ru](https://download.chillpaiper.ru/) or [GitHub Releases](https://github.com/ChillPaiper/ChillLauncher/releases/latest).
