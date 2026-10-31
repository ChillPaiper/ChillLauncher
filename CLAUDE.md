# ChillLauncher

Minecraft Java launcher for Windows 10/11 x64 and Linux x86_64 (Tauri 2: Rust backend, vanilla JS UI). Owner communicates in Russian; answer in Russian. Current release: 1.9.1 (3D skin and play statistics on home, builds, WebView2 repair), branch `codex/release-1.9.1`.

## Layout

| Path | What it is |
| --- | --- |
| `src/` | Launcher UI. No framework, no bundler: `index.html` + ES modules in `src/js/`, entry `app.js`. Styles: `styles/base.css` (tokens, fonts), `layout.css`, `controls.css`, `pages.css`. `js/nav.js` keeps one page open at a time and sets `--dock-h`. |
| `src-tauri/src/` | Rust backend. All Tauri commands are registered in `lib.rs`. |
| `vpn-service/` | Go helper for rooms (Wintun adapter `10.10.0.0/28`, UDP direct + relay). Built into `src-tauri/embedded/chill-vpn-helper.exe` and embedded with `include_bytes!`. That .exe is git-ignored but required to compile on Windows. `cmd/chill-vpn-server` is the VPS broker. `wisp/` + `cmd/chill-wisp-server` is our own GUST/WISP download relay (only Mojang/loader hosts on :443, public IPs only); `cmd/chill-wisp-smoke` fetches the version manifest through any WISP endpoint. |
| `installer/`, `uninstaller/`, `setup-common/` | Custom Tauri setup. The installer embeds the launcher (gzip) and the uninstaller at build time (`installer/src-tauri/build.rs`). `uninstaller/build.rs` copies UI assets from `installer/src/`. |
| `auth-service/` | Node Ely.by OAuth broker (`auth.chillpaiper.ru`). Holds the client secret server-side. |
| `rooms-service/` | Legacy Node WebRTC signalling (`/rooms`), kept for old clients; deploy scripts health-check it. |
| `mirror-service/` | Go gateway on the VPS. Today it serves the CurseForge API proxy (`/mirror/v1/curseforge`, key stays on the server). The Google Drive file-mirror part is legacy. |
| `download-site-beta/` | Static download site and theme files (`themes/v1`, `themes/v2` are also read by Rust tests). |
| `design/` | Release build/verify/deploy scripts, plus `brand/` sources and `reference/` docs. |

## Toolchain (this machine)

Everything lives in `D:\DlyaClode` (override with `CHILL_TOOLS`): Git, Node 22, Go, Python 3.12, Rust 1.97.1 (`CARGO_HOME`/`RUSTUP_HOME` there), VS 2022 Build Tools, shared `node-tools` (playwright-core). Go/npm/pip caches are redirected there via user environment variables. Do not install anything to C: without asking.

Scripts dot-source `design/toolchain.ps1` (or import `design/toolchain.py`) instead of hard-coding paths. Windows' built-in OpenSSH is too old for the VPS key exchange, so use Git's OpenSSH (`$Tools.ssh`). The browser for UI checks is the user's portable Chromium at `C:\chrome-win\Chromium.exe`.

## Commands

```powershell
node --test src/js/*.test.js                          # UI unit tests
cargo test --manifest-path src-tauri/Cargo.toml       # backend tests
go test ./...                                         # in vpn-service/ and mirror-service/
node --test server.test.mjs                           # in auth-service/ and rooms-service/
go run ./cmd/chill-wisp-smoke -endpoint wss://...     # in vpn-service/: GUST relay smoke test
node design/verify-download-site-191.mjs http://127.0.0.1:4185/   # site check against a local static server
& .\design\build-release-191.ps1                    # full Windows release (run without redirecting stderr)
python design/linux/actions-release.py status|download   # Linux CI run for the release branch; download fills release-1.9.1/
python design/verify-release-191.py                   # checks embedded payloads, writes SHA256SUMS + latest.json
```

Linux packages are built by `.github/workflows/linux-release.yml` on every push to the release branch (deb + AppImage on Ubuntu 22.04, then Arch via `design/linux/package-arch.sh`).

## Infrastructure

- VPS `201.8.90.9` (Debian 12, Node 24 at `/usr/local/bin/node`, Caddy 2.11, SSH as root with the default `~/.ssh/id_ed25519`, host key `SHA256:PTJ2a+tpXjsaYk+J/L9o90gofARh16AGmI5UB5xvijo`; journald capped at 200 MB) runs everything:
  - download site: `/var/www/chilllauncher-download/current` → `releases/<id>`; deploy with `design/deploy-download-site-new-191.ps1 -Deploy`, then `-VerifyLive -DeploymentId <id>`;
  - `rooms.chillpaiper.ru`: Go broker `/vpn/v1` on :9089, Node rooms on :8788;
  - mirror gateway on :9088 (`/mirror/v1/*` on the download domain);
  - `auth.chillpaiper.ru`: Ely.by broker on :8787, `/opt/chilllauncher-auth/current`, secrets in `/etc/chilllauncher-auth.env` (root, 600). Deploy with `design/deploy-auth-new.ps1 -Deploy`; set `CHILL_ELYBY_CLIENT_ID`/`CHILL_ELYBY_CLIENT_SECRET` only to install or rotate credentials.
- The root disk is small (8.8 GB). Check `df -h /` before deploys; journald is meant to be capped at 200 MB.
- Password bots keep the VPS sshd busy, so it drops some new connections before the banner ("Connection timed out during banner exchange"). `deploy-download-site-new-191.ps1` retries ssh/scp on connection failures; do the same in other deploy scripts rather than touching the server's SSH settings.
- The old VPS `185.236.24.82` was removed by its owner on 2026-10-29; `147.45.124.56` was retired earlier. The Windows scripts use `$Tools.sshKey` from `design/toolchain.ps1`, not a key name.
- The mirror gateway is `design/apply-mirror-191.sh`: systemd `chilllauncher-mirror` runs as user `chilllauncher-drive` on 127.0.0.1:9088 with `-curseforge-key-file=/var/lib/chilllauncher-drive/curseforge.key` (key 600, server only). Send the key on stdin with `with-key`; never on the command line or in the repo.
- GUST relay (not deployed yet): `design/deploy-wisp.ps1` builds and checks it, `-Deploy` installs it to `/opt/chilllauncher-wisp` on 127.0.0.1:9090 behind `wisp.chillpaiper.ru` (Caddy block `# BEGIN/END CHILLLAUNCHER WISP`), `-VerifyLive` runs the smoke test. The DNS record must be DNS only (grey cloud). After that, point `DEFAULT_ENDPOINT` in `src-tauri/src/version/gust.rs` to it.
- All domains sit behind Cloudflare. Each service has its own Caddy block; deploy scripts replace only their own block (`# BEGIN/END CHILLLAUNCHER ...` markers or the domain block).

## Conventions and gotchas

- UI strings are written in Russian in the source. `src/js/locale-messages.js` maps each Russian string to English. When you add UI text, add its translation there.
- The backend validates every URL against host allowlists and caps response sizes. Keep that style for new network code.
- Release scripts carry the version in their names (`*-191.*`); for the next release rename them and update the version strings, the branch in the workflow and `design/linux/actions-release.py`. `design/source-audit-191.py` lists the files that make up the current toolchain.
- `design/deploy-download-site-new-191.ps1` uploads the current site files. Only the current release and one previous release stay on the server (the owner's rule; GitHub keeps the rest). The previous one in `$carriedReleases` is reused from the live site when it has them (the server hard-links them). When the live site has none (a new server), the script uploads the whole local folder `download-site-beta/release-1.8.x` (git-ignored). After a deploy, delete older `releases/<id>` snapshots on the server so nothing older stays there.
- Server-side Node services run through a `current` symlink. `auth-service/server.mjs` starts only when it is the main module, so its unit uses `node --preserve-symlinks-main`.
- Windows PowerShell adds a BOM to text piped into native programs; set `$OutputEncoding = [Text.UTF8Encoding]::new($false)` first.
- Dead code: `src-tauri/src/rooms.rs` and `src/js/rooms-p2p.js` (old WebRTC rooms). The UI only uses `vpn_rooms.rs`.
- The site is `index.html` + `downloads.css` + `downloads.js`; the verify script relies on its ids and `.os-options` / `.distro-options` labels. It honours `prefers-reduced-motion`. Entrance animations use `translate`, not `transform`. Don't rotate large elements: it widens their box and makes phones scroll sideways.
- Design (launcher, setup, site): visual reference linear.app (dark product minimalism: hairline separators instead of cards, quiet surfaces). Palette: near-black surfaces and one azure accent `#4593ff` with dark text on it (the owner dropped violet). Font: Tektur (SIL OFL; one variable woff2 subset to Latin and Cyrillic, weights 400–900 and a width axis) for all UI text. It is in `src/assets/fonts`, `download-site-beta/assets/fonts` and `installer/src/fonts` (the setup). Tektur's lowercase Cyrillic д looks like a Latin g, and the owner has seen that. A monospace face only for the console log and shell commands. Make design changes only as the owner asks. No dropdown or disclosure triangles, no decorative dots, no `·`/`•` separators between data words (use plain spaces). Flat hairline lists, not cards; no decorative icons (the Microsoft/Ely.by marks on the login tabs stay). Shapes: rounded panels (`--radius` 10, `--radius-lg` 16, `--radius-xl` 20), pill tabs and switches, flat buttons (lit top edge, light up on hover, scale to .97 when pressed). The home stage keeps its title on the left; the right column (`js/home.js`, `styles/home.css`) shows the account's skin in 3D (skinview3d, same body type as the Skin page via the `chill-skin` event from `skins.js`), standing still: it draws only while the player turns it (full frame rate, like the Skin page) and stops about a second after. The owner found the first animations laggy and ugly; new ones come later from the owner's storyboards. A 30 fps cap made dragging stutter, so don't cap it; under it the player's statistics from `get_play_history`. The owner rejected islands, biome art and decorative lines there; add no pictures without asking. The installer and uninstaller share `installer/src/setup.css`, in the launcher's look and motion: one rounded panel on the flat frame, switch rows (no hairlines between them) instead of check boxes, a cascade per screen, pinned action buttons, and a CSS fold (`.fold.is-open`) for the removal warning.
- Motion: the owner wants rich, smooth animation everywhere. The spring easings `--spring` (about 8 % overshoot) and `--spring-soft` are `linear()` curves in `base.css`, with bezier fallbacks. `js/motion.js` glides one highlight under the active rail link, tab or segment: the leading edge springs ahead and the trailing edge follows, clamped to the group's items so it never leaves the group. It animates only `translate` and `scale` with the Web Animations API (composited, so it stays smooth while a page opens), and skips calls for an unchanged target. It measures `offsetLeft/Top`, so never animate `translate` on a group whose children it measures; animate the items instead. One outline per control: a group draws the border and its sliding pill only lifts with a shadow; text fields show focus with their accent border alone (no ring, no outline), and keyboard focus elsewhere is one ring over the element's edge. The rail's bottom hairline sits level with the launch bar's (98 px tall bar, 16 px rail bottom padding). Picking a profile replays the rail account's entrance (`.is-switching`). Pages show their panel at once and cascade their content in; only small areas (page headers, the home title) get a blur. Animate `translate`, `scale` and `opacity`, and keep `prefers-reduced-motion` working: `base.css` cuts all durations, and `ram.js` checks it for its JS spring. An entrance inside a scroll area must never push content past its edge, because that flashes a scrollbar: let it settle from above or clip the list (`overflow-y: clip`). The site uses the same springs: features and the footer reveal on scroll (`.can-reveal` from `downloads.js`), and the screenshot tilts only under a mouse (`hover: hover` and `pointer: fine`), never on phones. The screenshot is not sticky, so it stays put in both systems. The system pill glides like the launcher's; the Linux blocks sit in `.fold` wrappers whose height `downloads.js` animates, and they get `hidden` only after folding shut (the verify script waits for that).
- Settings: the save bar (`#settings-save-bar`) appears only while the form differs from the restored values (snapshot in `settings.js`). Memory is `js/ram.js`: a switch-like track over an invisible native range (`step=1`, so the knob follows the pointer exactly; the value snaps to 256 MB and the right end is exactly the system maximum), plus a field for typing MB. Read it with `getRam()` and restore it with `setRam()`.
- Themes set palette tokens (`js/themes.js` `TOKENS`); `--line` is derived from the theme's `border`, `--ok` is fixed. Seasonal themes are paused (`SEASONAL_THEMES_AVAILABLE = false`): settings show them crossed out, a saved choice is kept but not applied. The theme files on the site are still served unchanged for 1.8.4 clients.
- Windows tray (`src-tauri/src/tray.rs`): while a room is active (`vpn_rooms::room_active()`), closing or "hide launcher" keeps the app in the tray so the room survives. Linux only minimizes.
- NVIDIA on Linux: `platform::prepare_linux_webview()` sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` (and `__NV_DISABLE_EXPLICIT_SYNC=1` for the proprietary driver) before the webview starts; `clean_child_env` keeps them out of the Minecraft process.
- Play history: `src-tauri/src/storage/history.rs` records each game session (start, end, version, loader, build) in `play_history.json` in the app data folder; nothing is sent anywhere.
- Builds (`js/builds.js`, `storage/builds.rs`, `builds.json` in app data): a named version + loader whose mods live in `version_mods/build-<id>`, swapped in by the per-version mod isolation at launch (`launch_game` takes `build`). Builds need isolation on. While the launch bar shows the build's version and loader, the build is active: the Mods tab installs into it and Play launches it.
- Default skins are `src/assets/skins/steve.png` (classic) and `alex.png` (slim), supplied by the owner.
- WebView2 (`setup-common/webview2.rs`, used by the launcher's `main.rs` and the setup): before any window, if the runtime does not work, it offers an elevated repair (`--repair-webview2`: removes the stale EdgeUpdate client key only when the runtime files are gone, then runs Microsoft's bootstrapper), then a private Fixed Version runtime (pinned URL and SHA-256) in `%LOCALAPPDATA%\ChillLauncher\WebView2Runtime`, used through `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER`. To move to a newer fixed runtime, update `FIXED_VERSION`, `FIXED_URL` and `FIXED_SHA256` together.
- Release binaries, `target/`, `release-*`, `design/_work*` are git-ignored. GitHub releases hold the binaries.
