# ChillLauncher 1.8.3 — 8 October 2026

## Requested changes implemented

- Per-version loader selection persists in `selected_loaders_by_version`, with validated legacy `selected_loader` fallback. Refreshing installed status/catalogs does not overwrite preferences. Remembered types stay visible while the loader catalog loads or is offline; launching captures the version/loader pair before awaits.
- Client Type menu has a Catalogs section with CurseForge and plugin shortcuts. The actions retain the selected client loader. Action labels wrap within their bounds; flex rows no longer shrink below their text. Both shortcuts explicitly open the catalog tab.
- Default `hide_restore` hides the native window after Java spawns, keeps rooms/logs/process monitoring alive, and restores after the last game exits. `hide_exit` exits after successful final completion; any game failure restores with the console. `keep` leaves the window open. Draft settings save/discard/reload tested. Window operations happen outside the session mutex to avoid blocking the UI thread.
- Existing installation/removal behavior and all theme PNG/JSON bytes unchanged. Versions bumped to 1.8.3; new build/deploy/publisher/verification scripts preserve previous releases and tags.

## Google verification

- User explicitly supplied `D:/DOWNload/google3d6c0f92114ea1a6.html` for upload to `https://download.chillpaiper.ru/`.
- Exact bytes copied to site source and uploaded to the current VPS root; existing differing file would not be overwritten. Public HTTPS 200, no redirect, exact bytes verified using curl. SHA256 `4ead625969fa7e3518e53227581bb835a294bc64e6369ff0a825968e8283e6d1`.
- Every new 183 deployment includes the verification file, preserving ownership. Human must click Confirm in their Search Console and inspect Security Issues/request review if available. Upload alone does not remove the Chrome warning. Current 1.8.2 setup is NotSigned; no claim of Google approval or antivirus clearance.
- Initial Python-urllib default User-Agent got HTTP 403 through Cloudflare, while standard curl and launcher User-Agent both succeed. Verification helper now checks with curl. No WAF/security settings changed.

## Validation

- 16 JS tests passed, including three persistence regressions.
- 16 Rust launch tests passed, including four multiple-game/policy/crash tests. After the last mutex refinement, the four policy checks passed again and all final components were rebuilt.
- UI fixture checked using local headless Chromium 151 in an isolated profile, because cua/node_repl/default exec failed sandbox setup (`helper_unknown_error: setup refresh had errors`). Escalated shell executions work. Native installed apps/game/user data were not operated.
- 900x600 QA: per-version choices, reload, catalog refresh, CurseForge JEI shortcut, plugin shortcut, settings discard/save/reload all passed; action text fully contained; no page errors/horizontal overflow. Screenshots/proof: `design/_work183/type-menu.png`, `game-settings.png`, `ui-proof.json`. Downloaded test browser stays ignored in `_work183/browsers`.
- Real CurseForge gateway authenticated searches, JEI Forge1.20.1 and Cloth Config Fabric1.20.1 JAR downloads, SHA1/length and required dependency compatibility passed. No key read/printed or service changed.
- Source credential/path audit and precise diff/whitespace checks passed. Unchanged source lines retain historical line endings. Historical untracked design files not included in commits.

## Publication completed

- Build pass 1 predates the final mutex refinement and was replaced before publication. Final pass completed; setup embeds the exact final launcher/uninstaller, portable contains the current helper, and site copies match. All native PE product/file versions are 1.8.3. Details in ignored `design/_work183/build-proof.json`.
- Portable: 38,283,264 bytes, SHA256 `358a84a8aa66ca7a2291650b18a4a37a9427b55fc7e2a975b008baf783cd60f8`.
- Setup: 38,916,608 bytes, SHA256 `d1339ba1d3b3a525b6dd07012debf51216e567a1cf380de75a231bf3f923c1ef`.
- Embedded uninstaller: 6,612,480 bytes, SHA256 `bfab3339d47ac3fafd65d836b811261030932dd8ddd0ad8b6d2c2f8bc9b577d6`.
- Helper: 7,652,352 bytes, SHA256 `daa1e107306585a9e72e63679f4dbd86be45a0ec87271837d8da6bcf4bda12f4`. Helper source and VPS network deployments unchanged.
- Exactly 44 reviewed source/site files committed and ordinarily pushed to private main: `69cd2c27b10af93a95beafdaa9c1d7818a68ebde`. No binaries, credentials, historical reports or unrelated untracked files staged. Tracked worktree clean.
- Private GitHub v1.8.3 release published with four verified assets: https://github.com/ChillPaiper/ChillLauncher/releases/tag/v1.8.3 . New tag equals source SHA; prior protected tags below unchanged. Source audit: 438 files, 53,513,504 bytes, passed.
- VPS deployment: `20261008T090906Z-c24cf212`, root `/var/www/chilllauncher-download/releases/20261008T090906Z-c24cf212`. Previous `/var/www/chilllauncher-download/releases/20261007T104600Z-ac4f300f` retained; Caddy backup `/etc/caddy/Caddyfile.before-download-new-20261008T090906Z-c24cf212`. 77,228,032-byte incremental archive; 1,197,984,255 bytes reused and 77,220,098 written. Valid Caddy configuration reloaded; rooms stayed healthy.
- Deploy183 VerifyLive passed direct origin and public DNS. Full public portable/setup streams match size/SHA256, updater metadata and no-store headers match. Public Google file is exact/HTTP200, no redirect. Old 1.8.2/1.8.1/1.8.0/1.7.8 downloads remain available.
- All seven public theme PNG/JSON pairs match local unchanged bytes: End/autumn/halloween/spring/summer revision3; winter/new-year revision4. CurseForge `available:true`, Minecraft gateway `ok:true` (existing protocol version1.7.2), rooms `ok:true`. No credential/service/network/game changes.
- Current public installer: https://download.chillpaiper.ru/release-1.8.3/ChillLauncher-Setup-1.8.3.exe?build=20261008-ui183 . Use only deploy/verify183 for current publication. Preview server stopped; headless browser contexts closed; all build/publisher/deploy/verification sessions completed. No outstanding automation or goal.

Protected tags: v1.8.2 `39542285dbad695a4646c930e55a8ef45dfeb084`; v1.8.1 `d3b0712c3d778c276a66c8ea3bb45f9fb6aab5a5`; v1.8.0 `faac7ad29454251dd9417bc6ad40a6be8fde0c3f`; v1.7.8 `3f20c20454ba985feb06ed908f3fc0cdeb768346`. Remote tag identities verified unchanged.

Current published version is 1.8.3. CurseForge remains active on VPS; key unchanged/private. Repository stays private; no force push/tag moves. Real game and room networking remain human-verified. Google ownership confirmation/review must be done in the human's Search Console; no Google approval or removal of the Chrome warning claimed.
