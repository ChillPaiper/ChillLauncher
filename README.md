# ChillLauncher

Minecraft Java launcher for Windows 10/11 x64. Current release: **1.8.3**.

The repository is private while the launcher is being polished. Downloads are served from [download.chillpaiper.ru](https://download.chillpaiper.ru/).

## Features

- Minecraft versions with version-specific Vanilla, Forge, Fabric, NeoForge, OptiFine and ForgeOptiFine availability.
- Microsoft, Ely.by and offline profiles; skins and separate game instances.
- Mods, shaders, textures, maps, modpacks and server plugins through Modrinth. CurseForge catalogs and downloads use the VPS gateway; the publisher API key stays on the server.
- Local Minecraft servers with their own interactive Windows terminal.
- Rooms with six-character invitation codes and up to 14 participants. The bundled Go helper creates **ChillAdapter** in `10.10.0.0/28`, tries an encrypted direct UDP connection and falls back to an encrypted relay.
- Classic and seven downloadable themes, including the End with an obsidian pillar and Ender Dragon, local caching, deletion and revision updates every 15 minutes. Seasonal weather fills the main scene and respects reduced-motion settings.
- Russian and English interface languages, applied after saving Settings and remembered between launches. Usernames, file paths and third-party content keep their original spelling.
- Game download gateway, Google Drive storage through server-side rclone and additional upstream mirrors. Client downloads retain file integrity checks; OAuth credentials stay on the server.
- Launcher update checks on every start, optional update notices and a manual check at the end of Settings. Installers download from the ChillLauncher server and must match the release size and SHA-256.
- Settings edits are drafts until saved; closing the window discards them.
- Setup and removal share the same interface. Clean setup warns before clearing the chosen installation folder; full removal lists the game and application folders before deleting profiles, versions, worlds, mods and saved account tokens. Ordinary removal preserves user data. Windows lists the installed application size.
- Settings use the same dropdowns as version selection, including interface language and download source. Automatic, Microsoft/Mojang, Google Drive, ChillLauncher VPS and BMCLAPI preferences are remembered locally. Catalogs use independent bounded requests, a validated local cache and a bundled full manifest for blocked/offline starts; a failed refresh preserves existing entries and download URLs.

- Game loader selections are remembered separately for each Minecraft version. The launcher window can hide while playing and return after the game, stay open, or exit after the game.

## Rooms

The host creates a room, opens a Minecraft world to LAN or starts a local Java server, then shares the room code. Minecraft LAN announcements and listening Java servers supply the actual connection address automatically. There is no manual port setting. Members show their selected account nickname, skin head and sign-in provider.

Keep both launchers and the host world running. The first adapter setup requests Windows administrator permission. Room TCP is limited to the host and the isolated subnet, with Java-specific Windows firewall rules and blocked system-service ports; it does not replace the system's default network connection. Other VPN routes can conflict with this subnet.

## Source layout

| Directory | Purpose |
| --- | --- |
| `src/` | Launcher HTML, CSS, JavaScript and assets |
| `src-tauri/` | Rust launcher backend |
| `installer/`, `uninstaller/` | Windows installation and removal |
| `vpn-service/` | Go network helper, adapter and relay |
| `mirror-service/` | Download gateway and rclone integration |
| `auth-service/` | Ely.by authentication broker |
| `rooms-service/` | Legacy room signalling compatibility |
| `download-site-beta/` | Download site and downloadable theme assets |
| `design/` | Release preparation, build and deployment scripts |

## Build 1.8.3

Requirements: Node.js, Rust, Go 1.24+, Windows C++ build tools and WebView2/Tauri build prerequisites. Install npm dependencies with `npm ci`.

```powershell
powershell -ExecutionPolicy Bypass -File design/build-release-183.ps1
python design/verify-release-183.py
```

The build script compiles the Go helper before the launcher, then builds the uninstaller and embeds both binaries into the setup program. Adjust the tool paths near the top of the script for your machine. The signed Wintun library and its licence are bundled under `vpn-service/adapter/`.

Targeted language and weather regression checks:

```powershell
node --test src/js/i18n.test.js src/js/locale-translate.test.js src/js/seasonal-weather-math.test.js
```

Runtime credentials, caches, local automation files and compiled release executables are excluded from Git. Release binaries and checksums are attached to the matching GitHub release.
