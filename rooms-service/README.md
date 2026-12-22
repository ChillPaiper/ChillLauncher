# ChillLauncher Rooms signaling

The service at `wss://rooms.chillpaiper.ru/rooms` creates invitation codes and exchanges WebRTC offers, answers, ICE candidates, presence, and local TCP channel control messages. Minecraft game bytes travel only through the peers' encrypted WebRTC DataChannel. The production service starts with `allowRelay: false`; it rejects game-data WebSocket frames. The older relay path remains opt-in for protocol regression tests and must not be enabled on the public service.

A host opens a Minecraft world to LAN or starts a local server, then creates a room using that local port. Guests join with its 26-character code and connect Minecraft to the loopback address supplied by their launcher. The room supports ten computers total: one host and up to nine guests. The host must keep its launcher and game running. Symmetric NAT and restrictive networks may prevent direct WebRTC; the client then suggests a manual Radmin VPN connection. There is no VPS game-traffic fallback.

## Protocol

Connect to `/rooms` and send `{"type":"create"}` or `{"type":"join","code":"<canonical code>"}` within ten seconds. The service replies with `created` or `joined`, then broadcasts `presence`. Codes use `ABCDEFGHJKLMNPQRSTUVWXYZ23456789` and are valid only while the host is connected. Share a code only with intended guests.

Guests initiate WebRTC with `signal` messages containing offers and ICE candidates. The host answers using the guest's `peerId`. Each launcher sends `p2p-state` when its DataChannel opens; only after both report ready does the service emit `direct-ready`. A guest can then send `open` to allocate a local Minecraft TCP channel. The host dials its own loopback game port and replies `ready`. Control and close messages use the WebSocket; data frames with opcode `1` use WebRTC only. Data frames contain a one-byte opcode, a four-byte big-endian channel ID, and at most 16 KiB of payload. Opcode `2` closes a channel.

The service caps itself at 200 rooms and 1000 WebSocket connections. Each source address may hold up to 24 rooms and create up to 24 per minute. A room expires after 12 hours, and a service restart disconnects active rooms. `GET /rooms/health` returns aggregate counts without room codes.

## Development and deployment

Node.js 24 LTS is used on the new VPS. Run `npm ci`, `npm test`, and `npm start` from this directory for local development. The process binds to `127.0.0.1:8788`; only Caddy's HTTPS endpoint is public. `node smoke-public.mjs` tests the deployed WSS signaling path without sending game data.

On Windows, run `design/deploy-rooms-signal-new.ps1` from the repository with `-PackageOnly` to verify the archive or `-Deploy` to publish on `194.48.143.155`. The script checks DNS and the pinned SSH host key, uploads a versioned release, runs tests on the VPS, validates Caddy, and rolls back if health checks fail. It replaces only the rooms route in Caddy and preserves the download website, which shares this VPS. The Ely.by auth service stays on the old VPS. The service has no persistent room database; restarting it requires hosts to create new rooms.

The Caddy route overwrites `X-Relay-Client-IP` with `{client_ip}`. If a CDN sits in front of Caddy, configure `trusted_proxies` with the actual proxy ranges. The Node service accepts that header only over loopback. Keep port 8788 private. Service errors are available through `journalctl -u chilllauncher-rooms`.

The connection budget is 48 concurrent WebSockets and 90 join attempts per minute per IPv4 address or IPv6 /64. IPv4-mapped addresses share the IPv4 budget. The service answers WebSocket pings explicitly and limits control frames and binary traffic independently.
