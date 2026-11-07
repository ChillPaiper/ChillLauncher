# ChillLauncher: Linux preview

Тестовая сборка для Linux. Совместимость с конкретной Astra проверяется отдельно. macOS запланирована на 2.0.

## Debian / Ubuntu / Astra, x86_64

Скопируй .deb на виртуальную машину и открой терминал в этой папке:

```sh
sudo apt install ./ChillLauncher-1.8.3-linux-amd64.deb
chilllauncher
```

Пакет собирается на Ubuntu 22.04. Нужны WebKitGTK 4.1 и GTK 3. Если apt сообщает, что зависимости недоступны, пришли версию ОС и текст ошибки. Для сохранения токенов Microsoft/Ely.by нужен работающий Secret Service (например, GNOME Keyring). Offline-аккаунт не требует хранилища паролей.

## Arch и производные, x86_64

Скопируй `PKGBUILD` и .deb в одну папку. Сборка пакета выполняется обычным пользователем:

```sh
sudo pacman -S --needed base-devel
makepkg -si
chilllauncher
```

## AppImage

```sh
chmod +x ChillLauncher-1.8.3-linux-x86_64.AppImage
./ChillLauncher-1.8.3-linux-x86_64.AppImage
```

Если недоступен FUSE, попробуй `./ChillLauncher-1.8.3-linux-x86_64.AppImage --appimage-extract-and-run`.

## Что проверить

1. Окно открывается, изменяет размер, настройки сохраняются после перезапуска.
2. Создай отдельную тестовую папку игры и Offline-аккаунт.
3. Скачай и запусти Vanilla 1.16.5 и актуальную версию; Java должна установиться автоматически при необходимости.
4. Выбери Forge/Fabric, закрой и открой лаунчер: тип должен сохраниться. Проверь установку и запуск.
5. Проверь скрытие лаунчера при запуске Minecraft и возвращение после выхода из игры.


Minecraft, Java, библиотеки и загрузчики модов приходят из официальных источников. Зеркала файлов удалены. Каталоги модов и служебные API лаунчера работают отдельно.

Комнаты с виртуальным адаптером пока доступны на Windows. На Linux доступны обычные серверы Minecraft. Linux-бета обновляется установкой нового пакета, игровые данные сохраняются.

## Ошибки

Сохрани текст из терминала (`chilllauncher 2>&1 | tee launcher-linux.log`), ошибку из консоли лаунчера и файл `launcher_debug.log` в тестовой папке Minecraft. Пришли название и версию дистрибутива, тип рабочего стола и результат `echo "$XDG_SESSION_TYPE"`.

## Сборка из исходников

В Linux установи зависимости из `.github/workflows/linux-preview.yml`, Node.js и Rust 1.97.1, затем:

```sh
npm ci
npm run tauri -- build --bundles deb,appimage
python3 design/linux/package-preview.py
```

Готовые файлы появятся в `release-linux-preview/`.

