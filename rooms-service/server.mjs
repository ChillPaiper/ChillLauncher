import { createServer } from 'node:http';
import { randomInt, randomUUID } from 'node:crypto';
import { realpathSync } from 'node:fs';
import { isIP } from 'node:net';
import { pathToFileURL } from 'node:url';
import WebSocket, { WebSocketServer } from 'ws';

const ALPHABET = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
const CODE_LENGTH = 26;
// The desktop bridge accepts at most 16 KiB of game data plus its 5-byte
// channel header. Reject larger WebSocket messages before forwarding them.
const MAX_FRAME_BYTES = 16 * 1024 + 5;
const MAX_BUFFERED_BYTES = 1024 * 1024;
const MAX_PARTICIPANTS = 10;
const MAX_CHANNELS_PER_ROOM = 64;
const MAX_CHANNELS_PER_GUEST = 16;
const CLOSED_CHANNEL_TTL_MS = 30_000;
const MAX_CLOSED_CHANNELS = 256;
const MAX_ROOMS = 200;
const MAX_ROOMS_PER_SOURCE = 24;
const MAX_CLIENTS = 1000;
const MAX_CLIENTS_PER_SOURCE = 48;
const MAX_JOINS_PER_MINUTE = 90;
const MAX_WIRE_CONTROL_PER_MINUTE = 120;
const MAX_BINARY_FRAMES_PER_SECOND = 2048;
const MAX_BINARY_BYTES_PER_SECOND = 16 * 1024 * 1024;
const MAX_ROOM_AGE_MS = 12 * 60 * 60 * 1000;
const OPEN_TIMEOUT_MS = 30_000;
const INIT_TIMEOUT_MS = 10_000;
const HEARTBEAT_MS = 30_000;
const ACTION_WINDOW_MS = 60_000;
const MAX_CREATES_PER_MINUTE = 60;
const MAX_CREATES_PER_SOURCE_PER_MINUTE = 24;
const MAX_CONTROL_MESSAGES_PER_MINUTE = 240;

export const ROOM_CODE_PATTERN = /^[ABCDEFGHJKLMNPQRSTUVWXYZ23456789]{26}$/;

function makeCode() {
  let code = '';
  for (let i = 0; i < CODE_LENGTH; i++) code += ALPHABET[randomInt(ALPHABET.length)];
  return code;
}

function frame(op, id, payload = Buffer.alloc(0)) {
  const bytes = Buffer.allocUnsafe(5 + payload.length);
  bytes[0] = op;
  bytes.writeUInt32BE(id, 1);
  payload.copy(bytes, 5);
  return bytes;
}

function isId(value) {
  return Number.isInteger(value) && value >= 1 && value <= 0xffffffff;
}

// Only the local reverse proxy may supply a single, overwritten client IP.
// IPv4-mapped addresses share the IPv4 bucket. Group native IPv6 by /64.
function canonicalAddress(value) {
  if (typeof value !== 'string' || value.includes('%')) return null;
  if (isIP(value) === 4) return value;
  if (isIP(value) !== 6) return null;
  const ip = new URL('http://[' + value + ']/').hostname.slice(1, -1);
  const mapped = /^::ffff:([a-f0-9]+):([a-f0-9]+)$/.exec(ip);
  if (!mapped) return ip;
  const hi = parseInt(mapped[1], 16), lo = parseInt(mapped[2], 16);
  return [hi >> 8, hi & 255, lo >> 8, lo & 255].join('.');
}

export function sourceForRequest(req) {
  const remote = canonicalAddress(req.socket.remoteAddress);
  const forwarded = remote === '127.0.0.1' || remote === '::1'
    ? canonicalAddress(req.headers['x-relay-client-ip']) : null;
  const ip = forwarded || remote || 'unknown';
  if (!ip.includes(':')) return ip;
  const [a, b] = ip.split('::');
  const left = a ? a.split(':') : [];
  const right = b ? b.split(':') : [];
  return [...left, ...Array(8 - left.length - right.length).fill('0'), ...right]
    .slice(0, 4).join(':') + '::/64';
}

function sendJson(peer, value) {
  if (peer.ws.readyState !== WebSocket.OPEN) return false;
  if (peer.ws.bufferedAmount > MAX_BUFFERED_BYTES) {
    peer.ws.terminate();
    return false;
  }
  peer.ws.send(JSON.stringify(value));
  return true;
}

function sendFrame(peer, bytes) {
  if (peer.ws.readyState !== WebSocket.OPEN) return false;
  if (peer.ws.bufferedAmount > MAX_BUFFERED_BYTES) {
    peer.ws.terminate();
    return false;
  }
  peer.ws.send(bytes, { binary: true });
  return true;
}

export function createRoomsServer({
  host = '127.0.0.1',
  port = 8788,
  heartbeatMs = HEARTBEAT_MS,
  allowedOrigins = [],
  allowRelay = false,
} = {}) {
  const rooms = new Map();
  const clients = new Set();
  const createTimes = [];
  const createTimesBySource = new Map();
  const joins = new Map();
  const connected = new Map();
  const wss = new WebSocketServer({
    noServer: true, maxPayload: MAX_FRAME_BYTES, perMessageDeflate: false,
    autoPong: false, maxFragments: 128, maxBufferedChunks: 256, closeTimeout: 1500,
  });
  const server = createServer((req, res) => {
    if (req.method === 'GET' && (req.url === '/rooms/health' || req.url === '/health')) {
      const body = JSON.stringify({ ok: true, rooms: rooms.size, clients: clients.size });
      res.writeHead(200, {
        'content-type': 'application/json; charset=utf-8',
        'content-length': Buffer.byteLength(body),
        'cache-control': 'no-store',
        'x-content-type-options': 'nosniff',
      });
      res.end(body);
      return;
    }
    res.writeHead(404, { 'content-type': 'text/plain; charset=utf-8' });
    res.end('Not found');
  });

  function removeChannel(room, channel, sender = null) {
    if (!room.channels.delete(channel.id)) return;
    clearTimeout(channel.timer);
    room.closedChannels.set(channel.id, { guest: channel.guest, expires: Date.now() + CLOSED_CHANNEL_TTL_MS });
    if (room.closedChannels.size > MAX_CLOSED_CHANNELS) {
      room.closedChannels.delete(room.closedChannels.keys().next().value);
    }
    if (sender !== channel.guest) sendFrame(channel.guest, frame(2, channel.id));
    if (sender !== room.host) sendFrame(room.host, frame(2, channel.id));
  }

  function broadcastPresence(room) {
    const message = { type: 'presence', participants: 1 + room.guests.size };
    sendJson(room.host, message);
    for (const guest of room.guests) sendJson(guest, message);
  }

  function closeRoom(room) {
    if (rooms.get(room.code) !== room) return;
    rooms.delete(room.code);
    for (const channel of room.channels.values()) clearTimeout(channel.timer);
    room.channels.clear();
    room.closedChannels.clear();
    room.directPeers.clear();
    for (const guest of room.guests) {
      guest.room = null;
      guest.role = null;
      guest.ws.close(1001, 'Room closed');
    }
    room.guests.clear();
    room.host.room = null;
    room.host.role = null;
    room.host.ws.close(1000, 'Room closed');
  }

  function cleanupPeer(peer) {
    clearTimeout(peer.initTimer);
    if (!clients.delete(peer)) return;
    const count = connected.get(peer.source) - 1;
    if (count) connected.set(peer.source, count);
    else connected.delete(peer.source);
    const room = peer.room;
    if (!room) return;
    peer.room = null;
    if (peer.role === 'host') {
      closeRoom(room);
      return;
    }
    room.guests.delete(peer);
    room.directPeers.delete(peer.id);
    sendJson(room.host, { type: 'peer-left', peerId: peer.id });
    for (const channel of [...room.channels.values()]) {
      if (channel.guest === peer) removeChannel(room, channel, peer);
    }
    if (rooms.get(room.code) === room) broadcastPresence(room);
  }

  function reject(peer, message) {
    sendJson(peer, { type: 'error', message });
    peer.ws.close(1008, 'Invalid request');
  }

  function allocateChannelId(room) {
    for (let tries = 0; tries < MAX_CHANNELS_PER_ROOM + 1; tries++) {
      const id = room.nextId;
      room.nextId = id === 0xffffffff ? 1 : id + 1;
      if (!room.channels.has(id) && !room.closedChannels.has(id)) return id;
    }
    return null;
  }

  function handleInitial(peer, message) {
    if (message.type === 'create') {
      if (message.hostPort !== undefined && (!Number.isInteger(message.hostPort)
        || message.hostPort < 1 || message.hostPort > 65535)) {
        reject(peer, 'Invalid Minecraft port');
        return;
      }
      const now = Date.now();
      while (createTimes.length && createTimes[0] <= now - ACTION_WINDOW_MS) createTimes.shift();
      if (rooms.size >= MAX_ROOMS || createTimes.length >= MAX_CREATES_PER_MINUTE) {
        reject(peer, 'Room capacity reached; try again later');
        return;
      }
      let sourceRooms = 0;
      for (const room of rooms.values()) if (room.source === peer.source) sourceRooms++;
      if (sourceRooms >= MAX_ROOMS_PER_SOURCE) {
        reject(peer, 'Too many rooms from this address; try again later');
        return;
      }
      const sourceTimes = createTimesBySource.get(peer.source) ?? [];
      while (sourceTimes.length && sourceTimes[0] <= now - ACTION_WINDOW_MS) sourceTimes.shift();
      if (sourceTimes.length >= MAX_CREATES_PER_SOURCE_PER_MINUTE) {
        reject(peer, 'Too many rooms created from this address; try again later');
        return;
      }
      createTimes.push(now);
      sourceTimes.push(now);
      createTimesBySource.set(peer.source, sourceTimes);
      let code;
      do { code = makeCode(); } while (rooms.has(code));
      const room = {
        code, source: peer.source, host: peer, hostPort: message.hostPort ?? null,
        guests: new Set(), directPeers: new Set(),
        channels: new Map(), closedChannels: new Map(), nextId: 1, createdAt: now,
      };
      rooms.set(code, room);
      peer.room = room;
      peer.role = 'host';
      clearTimeout(peer.initTimer);
      sendJson(peer, { type: 'created', code, participants: 1 });
      broadcastPresence(room);
      return;
    }
    if (message.type === 'join') {
      const now = Date.now();
      let quota = joins.get(peer.source);
      if (!quota || quota.until <= now) {
        if (!quota && joins.size >= 4096) {
          for (const [source, item] of joins) if (item.until <= now) joins.delete(source);
          if (joins.size >= 4096) return reject(peer, 'Room service busy');
        }
        quota = { count: 0, until: now + ACTION_WINDOW_MS };
        joins.set(peer.source, quota);
      }
      if (++quota.count > MAX_JOINS_PER_MINUTE) return reject(peer, 'Too many join attempts');
      if (typeof message.code !== 'string' || !ROOM_CODE_PATTERN.test(message.code)) {
        reject(peer, 'Invalid room code');
        return;
      }
      const room = rooms.get(message.code);
      if (!room) {
        reject(peer, 'Room not found');
        return;
      }
      if (room.guests.size + 1 >= MAX_PARTICIPANTS) {
        reject(peer, 'Room is full');
        return;
      }
      room.guests.add(peer);
      peer.room = room;
      peer.role = 'guest';
      clearTimeout(peer.initTimer);
      sendJson(peer, { type: 'joined', code: room.code, participants: 1 + room.guests.size,
        peerId: peer.id, hostPort: room.hostPort });
      sendJson(room.host, { type: 'peer-joined', peerId: peer.id });
      broadcastPresence(room);
      return;
    }
    reject(peer, 'First message must create or join a room');
  }

  function handleOpen(peer, message) {
    const room = peer.room;
    if (peer.role !== 'guest' || typeof message.request !== 'string'
      || message.request.length < 1 || message.request.length > 64) {
      reject(peer, 'Invalid channel request');
      return;
    }
    if (!allowRelay && (!peer.directReady || !room.directPeers.has(peer.id))) {
      sendJson(peer, { type: 'error', request: message.request,
        message: 'Прямое соединение ещё не установлено. Если оно не появится, подключитесь через Radmin VPN.' });
      return;
    }
    for (const channel of room.channels.values()) {
      if (channel.guest === peer && channel.request === message.request) {
        sendJson(peer, { type: 'opened', request: message.request, id: channel.id, transport: channel.transport });
        return;
      }
    }
    let guestChannels = 0;
    for (const channel of room.channels.values()) if (channel.guest === peer) guestChannels++;
    if (room.channels.size >= MAX_CHANNELS_PER_ROOM || guestChannels >= MAX_CHANNELS_PER_GUEST) {
      sendJson(peer, { type: 'error', request: message.request, message: 'Too many open channels' });
      return;
    }
    const id = allocateChannelId(room);
    if (id === null) {
      sendJson(peer, { type: 'error', request: message.request, message: 'No channel IDs available' });
      return;
    }
    const transport = peer.directReady && room.directPeers.has(peer.id) ? 'direct' : 'relay';
    const channel = { id, guest: peer, request: message.request, ready: false, timer: null, transport };
    room.channels.set(id, channel);
    channel.timer = setTimeout(() => {
      if (room.channels.get(id) !== channel) return;
      sendJson(peer, { type: 'error', id, message: 'Host did not accept the connection' });
      removeChannel(room, channel);
    }, OPEN_TIMEOUT_MS);
    channel.timer.unref();
    sendJson(peer, { type: 'opened', request: message.request, id, transport });
    sendJson(room.host, { type: 'open', id, peerId: peer.id, transport });
  }

  function handleHostAnswer(peer, message) {
    const room = peer.room;
    if (peer.role !== 'host' || !isId(message.id)) {
      reject(peer, 'Invalid channel response');
      return;
    }
    const channel = room.channels.get(message.id);
    if (!channel) return;
    if (message.type === 'ready') {
      if (channel.ready) return;
      channel.ready = true;
      clearTimeout(channel.timer);
      sendJson(channel.guest, { type: 'ready', id: channel.id });
    } else {
      const detail = typeof message.message === 'string'
        ? message.message.slice(0, 160) : 'Host could not open the world';
      sendJson(channel.guest, { type: 'error', id: channel.id, message: detail });
      removeChannel(room, channel);
    }
  }

  function handleSignal(peer, message) {
    const signal = message.signal;
    if (!signal || typeof signal !== 'object' || Array.isArray(signal)
      || !['offer', 'answer', 'candidate'].includes(signal.kind)
      || JSON.stringify(signal).length > 12 * 1024
      || (peer.role === 'host' && signal.kind === 'offer')
      || (peer.role === 'guest' && signal.kind === 'answer')) {
      reject(peer, 'Invalid peer signal');
      return;
    }
    if (signal.kind === 'candidate') {
      if (typeof signal.candidate !== 'string' || signal.candidate.length > 2048) {
        reject(peer, 'Invalid ICE candidate');
        return;
      }
    } else if (typeof signal.sdp !== 'string' || signal.sdp.length < 1 || signal.sdp.length > 10 * 1024) {
      reject(peer, 'Invalid session description');
      return;
    }
    if (peer.role === 'guest') {
      sendJson(peer.room.host, { type: 'signal', peerId: peer.id, signal });
      return;
    }
    const guest = [...peer.room.guests].find((candidate) => candidate.id === message.peerId);
    if (!guest) {
      reject(peer, 'Unknown peer');
      return;
    }
    sendJson(guest, { type: 'signal', peerId: 'host', signal });
  }

  function handleDirectState(peer, message) {
    if (typeof message.ready !== 'boolean') {
      reject(peer, 'Invalid peer state');
      return;
    }
    const room = peer.room;
    let guest;
    if (peer.role === 'host') {
      guest = [...room.guests].find((candidate) => candidate.id === message.peerId);
      if (!guest) {
        reject(peer, 'Unknown peer');
        return;
      }
      if (message.ready) room.directPeers.add(guest.id);
      else room.directPeers.delete(guest.id);
    } else {
      guest = peer;
      guest.directReady = message.ready;
    }
    if (!message.ready) {
      sendJson(room.host, { type: 'direct-lost', peerId: guest.id });
      sendJson(guest, { type: 'direct-lost', peerId: 'host' });
      for (const channel of [...room.channels.values()]) {
        if (channel.guest === guest && channel.transport === 'direct') removeChannel(room, channel);
      }
    } else if (guest.directReady && room.directPeers.has(guest.id)) {
      sendJson(room.host, { type: 'direct-ready', peerId: guest.id });
      sendJson(guest, { type: 'direct-ready', peerId: 'host' });
    }
  }

  function handleText(peer, bytes) {
    let message;
    try { message = JSON.parse(bytes.toString('utf8')); } catch {
      reject(peer, 'Invalid JSON');
      return;
    }
    if (!message || typeof message !== 'object' || Array.isArray(message)) {
      reject(peer, 'Invalid request');
      return;
    }
    if (!peer.room) {
      handleInitial(peer, message);
    } else if (message.type === 'open') {
      handleOpen(peer, message);
    } else if (message.type === 'ready' || message.type === 'error') {
      handleHostAnswer(peer, message);
    } else if (message.type === 'signal') {
      handleSignal(peer, message);
    } else if (message.type === 'p2p-state') {
      handleDirectState(peer, message);
    } else if (message.type === 'close' && peer.role === 'host') {
      closeRoom(peer.room);
    } else {
      reject(peer, 'Unsupported request');
    }
  }

  function handleBinary(peer, bytes) {
    if (!peer.room || bytes.length < 5) {
      reject(peer, 'Invalid binary frame');
      return;
    }
    const op = bytes[0];
    const id = bytes.readUInt32BE(1);
    const channel = peer.room.channels.get(id);
    if (!channel && id) {
      const closed = peer.room.closedChannels.get(id);
      if (closed && closed.expires > Date.now()
        && (peer === peer.room.host || peer === closed.guest)) return;
    }
    if (!channel || !id || (peer !== peer.room.host && peer !== channel.guest)) {
      reject(peer, 'Unknown channel');
      return;
    }
    if (op === 2 && bytes.length === 5) {
      removeChannel(peer.room, channel, peer);
    } else if (op === 1 && bytes.length > 5 && channel.ready && channel.transport === 'relay' && allowRelay) {
      const destination = peer === peer.room.host ? channel.guest : peer.room.host;
      sendFrame(destination, bytes);
    } else {
      reject(peer, 'Invalid channel frame');
    }
  }

  server.on('upgrade', (req, socket, head) => {
    let pathname;
    try { pathname = new URL(req.url, 'http://127.0.0.1').pathname; } catch {
      socket.destroy();
      return;
    }
    const origin = req.headers.origin;
    if (pathname !== '/rooms' || (origin && !allowedOrigins.includes(origin))) {
      socket.write('HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n');
      socket.destroy();
      return;
    }
    if ((connected.get(sourceForRequest(req)) ?? 0) >= MAX_CLIENTS_PER_SOURCE) {
      socket.end('HTTP/1.1 429 Too Many Requests\r\nConnection: close\r\n\r\n');
      return;
    }
    if (clients.size >= MAX_CLIENTS) {
      socket.write('HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n');
      socket.destroy();
      return;
    }
    wss.handleUpgrade(req, socket, head, (ws) => wss.emit('connection', ws, req));
  });

  wss.on('connection', (ws, req) => {
    const peer = {
      ws, id: randomUUID(), source: sourceForRequest(req), room: null, role: null,
      directReady: false, alive: true, initTimer: null,
      controlWindowStart: Date.now(), controlCount: 0,
      binaryStart: Date.now(), frames: 0, bytes: 0,
      wireStart: Date.now(), wireCount: 0,
    };
    clients.add(peer);
    connected.set(peer.source, (connected.get(peer.source) ?? 0) + 1);
    peer.initTimer = setTimeout(() => {
      if (!peer.room) reject(peer, 'Room handshake timed out');
    }, INIT_TIMEOUT_MS);
    peer.initTimer.unref();
    ws.on('message', (data, isBinary) => {
      if (ws.readyState !== WebSocket.OPEN) return;
      const bytes = Buffer.isBuffer(data) ? data : Buffer.from(data);
      if (isBinary) {
        const now = Date.now();
        if (now - peer.binaryStart >= 1000) {
          peer.binaryStart = now;
          peer.frames = peer.bytes = 0;
        }
        peer.bytes += bytes.length;
        if (++peer.frames > MAX_BINARY_FRAMES_PER_SECOND || peer.bytes > MAX_BINARY_BYTES_PER_SECOND) {
          return reject(peer, 'Binary frame limit exceeded');
        }
        handleBinary(peer, bytes);
      } else {
        const now = Date.now();
        if (now - peer.controlWindowStart >= ACTION_WINDOW_MS) {
          peer.controlWindowStart = now;
          peer.controlCount = 0;
        }
        peer.controlCount++;
        if (peer.controlCount > MAX_CONTROL_MESSAGES_PER_MINUTE) {
          reject(peer, 'Too many control messages');
        } else {
          handleText(peer, bytes);
        }
      }
    });
    function acceptControl() {
      if (ws.readyState !== WebSocket.OPEN) return false;
      const now = Date.now();
      if (now - peer.wireStart >= ACTION_WINDOW_MS) {
        peer.wireStart = now;
        peer.wireCount = 0;
      }
      if (++peer.wireCount > MAX_WIRE_CONTROL_PER_MINUTE || ws.bufferedAmount > MAX_BUFFERED_BYTES) {
        ws.terminate();
        return false;
      }
      return true;
    }
    ws.on('ping', bytes => { if (acceptControl()) ws.pong(bytes); });
    ws.on('pong', () => { if (acceptControl()) peer.alive = true; });
    ws.on('close', () => cleanupPeer(peer));
    ws.on('error', () => {});
  });

  const heartbeat = setInterval(() => {
    const now = Date.now();
    for (const [source, quota] of joins) if (quota.until <= now) joins.delete(source);
    for (const [source, times] of createTimesBySource) {
      while (times.length && times[0] <= now - ACTION_WINDOW_MS) times.shift();
      if (!times.length) createTimesBySource.delete(source);
    }
    for (const room of rooms.values()) {
      if (Date.now() - room.createdAt >= MAX_ROOM_AGE_MS) closeRoom(room);
      for (const [id, closed] of room.closedChannels) {
        if (closed.expires <= Date.now()) room.closedChannels.delete(id);
      }
    }
    for (const peer of clients) {
      if (!peer.alive) {
        peer.ws.terminate();
        continue;
      }
      peer.alive = false;
      if (peer.ws.readyState === WebSocket.OPEN) peer.ws.ping();
    }
  }, heartbeatMs);
  heartbeat.unref();

  return {
    server,
    async listen() {
      await new Promise((resolve, reject) => {
        server.once('error', reject);
        server.listen(port, host, () => { server.off('error', reject); resolve(); });
      });
      return server.address();
    },
    async close() {
      clearInterval(heartbeat);
      for (const peer of clients) peer.ws.terminate();
      await new Promise((resolve) => wss.close(resolve));
      if (server.listening) await new Promise((resolve) => server.close(resolve));
    },
  };
}

// The production entry point goes through /opt/.../current, a symlink to a
// versioned release. Node resolves import.meta.url but keeps argv[1] as given.
export function isEntrypoint(argvPath) {
  return Boolean(argvPath) && import.meta.url === pathToFileURL(realpathSync(argvPath)).href;
}

if (isEntrypoint(process.argv[1])) {
  const rawPort = Number(process.env.ROOMS_PORT ?? 8788);
  if (!Number.isInteger(rawPort) || rawPort < 1 || rawPort > 65535) {
    console.error('ROOMS_PORT must be 1..65535');
    process.exitCode = 1;
  } else {
    const rooms = createRoomsServer({ port: rawPort });
    rooms.listen().then(() => {
      console.log(`ChillLauncher rooms listening on 127.0.0.1:${rawPort}`);
    }).catch((err) => {
      console.error(err);
      process.exitCode = 1;
    });
    const shutdown = () => void rooms.close().then(() => { process.exitCode = 0; });
    process.on('SIGTERM', shutdown);
    process.on('SIGINT', shutdown);
  }
}
