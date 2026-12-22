import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import WebSocket from 'ws';
import { createRoomsServer, isEntrypoint, ROOM_CODE_PATTERN, sourceForRequest } from './server.mjs';

test('the versioned current symlink can start the service', { skip: process.platform === 'win32' }, () => {
  const directory = mkdtempSync(join(tmpdir(), 'rooms-entry-'));
  try {
    const link = join(directory, 'server.mjs');
    symlinkSync(fileURLToPath(new URL('./server.mjs', import.meta.url)), link);
    assert.equal(isEntrypoint(link), true);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

const services = [];
const sockets = [];

afterEach(async () => {
  for (const ws of sockets.splice(0)) ws.terminate();
  for (const service of services.splice(0)) await service.close();
});

async function serviceUrl(options = {}) {
  const service = createRoomsServer({ port: 0, allowRelay: true, ...options });
  services.push(service);
  const address = await service.listen();
  return {
    ws: `ws://127.0.0.1:${address.port}/rooms`,
    http: `http://127.0.0.1:${address.port}`,
  };
}

async function connect(url, headers = {}) {
  const ws = new WebSocket(url, { perMessageDeflate: false, headers });
  sockets.push(ws);
  const inbox = [];
  const waiters = [];
  ws.on('message', (data, isBinary) => {
    const entry = isBinary
      ? { binary: true, data: Buffer.from(data) }
      : { binary: false, data: JSON.parse(data.toString()) };
    const index = waiters.findIndex((waiter) => waiter.predicate(entry));
    if (index >= 0) {
      const waiter = waiters.splice(index, 1)[0];
      clearTimeout(waiter.timer);
      waiter.resolve(entry.data);
    } else {
      inbox.push(entry);
    }
  });
  await new Promise((resolve, reject) => {
    ws.once('open', resolve);
    ws.once('error', reject);
  });
  return {
    ws,
    send(value) { ws.send(JSON.stringify(value)); },
    frame(op, id, payload = Buffer.alloc(0)) {
      const data = Buffer.alloc(5 + payload.length);
      data[0] = op;
      data.writeUInt32BE(id, 1);
      payload.copy(data, 5);
      ws.send(data);
    },
    next(predicate, timeoutMs = 2000) {
      const index = inbox.findIndex(predicate);
      if (index >= 0) return Promise.resolve(inbox.splice(index, 1)[0].data);
      return new Promise((resolve, reject) => {
        const waiter = { predicate, resolve, timer: null };
        waiter.timer = setTimeout(() => {
          const i = waiters.indexOf(waiter);
          if (i >= 0) waiters.splice(i, 1);
          reject(new Error('Timed out waiting for WebSocket message'));
        }, timeoutMs);
        waiters.push(waiter);
      });
    },
    json(type) { return this.next((entry) => !entry.binary && entry.data.type === type); },
    binary() { return this.next((entry) => entry.binary); },
  };
}

async function createRoom(url, headers = {}) {
  const host = await connect(url, headers);
  host.send({ type: 'create' });
  const created = await host.json('created');
  await host.json('presence');
  return { host, code: created.code };
}

async function joinRoom(url, code) {
  const guest = await connect(url);
  guest.send({ type: 'join', code });
  await guest.json('joined');
  await guest.json('presence');
  return guest;
}

test('signals peers and selects direct transport only when both ends are ready', async () => {
  const url = await serviceUrl({ allowRelay: false });
  const { host, code } = await createRoom(url.ws);
  const guest = await connect(url.ws);
  guest.send({ type: 'join', code });
  const joined = await guest.json('joined');
  assert.match(joined.peerId, /^[0-9a-f-]{36}$/);
  assert.deepEqual(await host.json('peer-joined'), { type: 'peer-joined', peerId: joined.peerId });
  await guest.json('presence');
  await host.json('presence');

  guest.send({ type: 'signal', signal: { kind: 'offer', sdp: 'v=0' } });
  assert.deepEqual(await host.json('signal'), {
    type: 'signal', peerId: joined.peerId, signal: { kind: 'offer', sdp: 'v=0' },
  });
  host.send({ type: 'signal', peerId: joined.peerId, signal: { kind: 'answer', sdp: 'v=0' } });
  assert.deepEqual(await guest.json('signal'), {
    type: 'signal', peerId: 'host', signal: { kind: 'answer', sdp: 'v=0' },
  });

  guest.send({ type: 'p2p-state', ready: true });
  guest.send({ type: 'open', request: 'before-host-ready' });
  assert.match((await guest.json('error')).message, /Radmin VPN/);

  host.send({ type: 'p2p-state', peerId: joined.peerId, ready: true });
  assert.equal((await host.json('direct-ready')).peerId, joined.peerId);
  assert.equal((await guest.json('direct-ready')).peerId, 'host');
  guest.send({ type: 'open', request: 'direct' });
  const direct = await guest.json('opened');
  assert.equal(direct.transport, 'direct');
  assert.deepEqual(await host.json('open'), {
    type: 'open', id: direct.id, peerId: joined.peerId, transport: 'direct',
  });
  host.send({ type: 'ready', id: direct.id });
  await guest.json('ready');
  host.send({ type: 'p2p-state', peerId: joined.peerId, ready: false });
  await host.json('direct-lost');
  await guest.json('direct-lost');
  assert.equal((await host.binary())[0], 2);
  assert.equal((await guest.binary())[0], 2);

  guest.send({ type: 'open', request: 'after-direct-failed' });
  assert.match((await guest.json('error')).message, /Radmin VPN/);
});

test('sends the host world port to joining guests', async () => {
  const url = await serviceUrl({ allowRelay: false });
  const host = await connect(url.ws);
  host.send({ type: 'create', hostPort: 25565 });
  const created = await host.json('created');
  await host.json('presence');

  const guest = await connect(url.ws);
  guest.send({ type: 'join', code: created.code });
  const joined = await guest.json('joined');
  assert.equal(joined.hostPort, 25565);
});

test('only a loopback Caddy connection can supply the room quota identity', () => {
  const source = ip => sourceForRequest({
    socket: { remoteAddress: '127.0.0.1' }, headers: { 'x-relay-client-ip': ip },
  });
  assert.equal(source('::ffff:192.0.2.1'), source('192.0.2.1'));
  assert.equal(source('2001:db8:1::1'), source('2001:db8:1::ffff'));
  assert.notEqual(source('2001:db8:1::1'), source('2001:db8:2::1'));
  assert.equal(sourceForRequest({
    socket: { remoteAddress: '203.0.113.10' },
    headers: { 'x-relay-client-ip': '198.51.100.10', 'cf-connecting-ip': '198.51.100.11' },
  }), '203.0.113.10');
  assert.equal(sourceForRequest({
    socket: { remoteAddress: '127.0.0.1' },
    headers: { 'x-relay-client-ip': '2001:0DB8:0:0:0:0:0:1' },
  }), '2001:db8:0:0::/64');
  assert.equal(sourceForRequest({
    socket: { remoteAddress: '127.0.0.1' },
    headers: { 'x-relay-client-ip': '198.51.100.10, 198.51.100.11' },
  }), '127.0.0.1');
});

test('one source cannot occupy the whole room pool', async () => {
  const url = await serviceUrl();
  const source = { 'X-Relay-Client-IP': '198.51.100.10' };
  for (let i = 0; i < 24; i++) await createRoom(url.ws, source);

  const blocked = await connect(url.ws, {
    ...source,
    'CF-Connecting-IP': '203.0.113.20',
    'X-Forwarded-For': '203.0.113.21',
  });
  blocked.send({ type: 'create' });
  assert.match((await blocked.json('error')).message, /Too many rooms from this address/);

  const other = await createRoom(url.ws, { 'X-Relay-Client-IP': '198.51.100.11' });
  assert.match(other.code, ROOM_CODE_PATTERN);
  assert.equal((await (await fetch(`${url.http}/rooms/health`)).json()).rooms, 25);
});

test('one source cannot churn rooms past its per-minute create limit', async () => {
  const url = await serviceUrl();
  const source = { 'X-Relay-Client-IP': '198.51.100.20' };
  for (let i = 0; i < 24; i++) {
    const { host } = await createRoom(url.ws, source);
    const closed = new Promise((resolve) => host.ws.once('close', resolve));
    host.send({ type: 'close' });
    await closed;
  }

  const blocked = await connect(url.ws, source);
  blocked.send({ type: 'create' });
  assert.match((await blocked.json('error')).message, /Too many rooms created from this address/);
  assert.equal((await (await fetch(`${url.http}/rooms/health`)).json()).rooms, 0);

  const other = await createRoom(url.ws, { 'X-Relay-Client-IP': '198.51.100.21' });
  assert.match(other.code, ROOM_CODE_PATTERN);
});

test('creates a private room with a strong canonical code and tracks presence', async () => {
  const url = await serviceUrl();
  const { host, code } = await createRoom(url.ws);
  assert.match(code, ROOM_CODE_PATTERN);
  assert.equal(code.length, 26);
  const health = await (await fetch(`${url.http}/rooms/health`)).json();
  assert.deepEqual(health, { ok: true, rooms: 1, clients: 1 });

  const guest = await joinRoom(url.ws, code);
  assert.deepEqual(await host.json('presence'), { type: 'presence', participants: 2 });
  guest.ws.close();
  assert.deepEqual(await host.json('presence'), { type: 'presence', participants: 1 });
});

test('rejects a noncanonical code without joining a room', async () => {
  const url = await serviceUrl();
  const { code } = await createRoom(url.ws);
  const guest = await connect(url.ws);
  guest.send({ type: 'join', code: `${code.slice(0, 5)}-${code.slice(5)}` });
  assert.match((await guest.json('error')).message, /Invalid room code/);
});

test('opens independent TCP channels and routes bytes both ways', async () => {
  const url = await serviceUrl();
  const { host, code } = await createRoom(url.ws);
  const guestA = await joinRoom(url.ws, code);
  await host.json('presence');
  const guestB = await joinRoom(url.ws, code);
  await host.json('presence');
  await guestA.json('presence');

  guestA.send({ type: 'open', request: 'a' });
  guestB.send({ type: 'open', request: 'b' });
  const a = await guestA.json('opened');
  const b = await guestB.json('opened');
  assert.notEqual(a.id, b.id);
  const hostOpenA = await host.json('open');
  const hostOpenB = await host.json('open');
  assert.deepEqual(new Set([hostOpenA.id, hostOpenB.id]), new Set([a.id, b.id]));

  host.send({ type: 'ready', id: a.id });
  host.send({ type: 'ready', id: b.id });
  assert.deepEqual(await guestA.json('ready'), { type: 'ready', id: a.id });
  assert.deepEqual(await guestB.json('ready'), { type: 'ready', id: b.id });

  guestA.frame(1, a.id, Buffer.from('guest-a'));
  assert.deepEqual(await host.binary(), Buffer.concat([
    Buffer.from([1]), Buffer.from([0, 0, 0, a.id]), Buffer.from('guest-a'),
  ]));
  host.frame(1, b.id, Buffer.from('to-b'));
  const reply = await guestB.binary();
  assert.equal(reply.readUInt32BE(1), b.id);
  assert.equal(reply.subarray(5).toString(), 'to-b');
  guestA.frame(2, a.id);
  const closed = await host.binary();
  assert.equal(closed[0], 2);
  assert.equal(closed.readUInt32BE(1), a.id);
});

test('only the host can answer and guests cannot write another guest channel', async () => {
  const url = await serviceUrl();
  const { host, code } = await createRoom(url.ws);
  const owner = await joinRoom(url.ws, code);
  await host.json('presence');
  const intruder = await joinRoom(url.ws, code);
  await host.json('presence');
  await owner.json('presence');
  owner.send({ type: 'open', request: 'mine' });
  const { id } = await owner.json('opened');
  await host.json('open');
  host.send({ type: 'ready', id });
  await owner.json('ready');

  intruder.frame(1, id, Buffer.from('steal'));
  assert.match((await intruder.json('error')).message, /Unknown channel/);
  owner.frame(1, id, Buffer.from('valid'));
  assert.equal((await host.binary()).subarray(5).toString(), 'valid');
});

test('host errors reach only the requesting guest and close that channel', async () => {
  const url = await serviceUrl();
  const { host, code } = await createRoom(url.ws);
  const guest = await joinRoom(url.ws, code);
  await host.json('presence');
  guest.send({ type: 'open', request: 'failed' });
  const { id } = await guest.json('opened');
  await host.json('open');
  host.send({ type: 'error', id, message: 'LAN world is not open' });
  assert.deepEqual(await guest.json('error'), { type: 'error', id, message: 'LAN world is not open' });
  const close = await guest.binary();
  assert.equal(close[0], 2);
  assert.equal(close.readUInt32BE(1), id);
});

test('late frames after a close do not disconnect the host or another guest', async () => {
  const url = await serviceUrl();
  const { host, code } = await createRoom(url.ws);
  const guest = await joinRoom(url.ws, code);
  await host.json('presence');
  guest.send({ type: 'open', request: 'race' });
  const { id } = await guest.json('opened');
  await host.json('open');
  host.send({ type: 'ready', id });
  await guest.json('ready');

  guest.frame(2, id);
  assert.equal((await host.binary()).readUInt32BE(1), id);
  host.frame(2, id);
  host.frame(1, id, Buffer.from('already buffered'));
  guest.frame(2, id);

  const second = await joinRoom(url.ws, code);
  await host.json('presence');
  await guest.json('presence');
  second.send({ type: 'open', request: 'still-alive' });
  const opened = await second.json('opened');
  assert.equal((await host.json('open')).id, opened.id);
  host.send({ type: 'ready', id: opened.id });
  await second.json('ready');
  second.frame(1, opened.id, Buffer.from('minecraft'));
  assert.equal((await host.binary()).subarray(5).toString(), 'minecraft');
});

test('room closes when the host leaves and caps membership at ten', async () => {
  const url = await serviceUrl();
  const { host, code } = await createRoom(url.ws);
  for (let i = 0; i < 9; i++) {
    await joinRoom(url.ws, code);
    await host.json('presence');
  }
  const eleventh = await connect(url.ws);
  eleventh.send({ type: 'join', code });
  assert.match((await eleventh.json('error')).message, /full/);
  host.ws.close();
  const gone = await new Promise((resolve) => {
    const guest = sockets[1];
    if (guest.readyState === WebSocket.CLOSED) return resolve(true);
    guest.once('close', () => resolve(true));
  });
  assert.equal(gone, true);
  assert.equal((await (await fetch(`${url.http}/rooms/health`)).json()).rooms, 0);
});

test('a frame larger than the desktop client accepts disconnects only its sender', async () => {
  const url = await serviceUrl();
  const { host, code } = await createRoom(url.ws);
  const guest = await joinRoom(url.ws, code);
  await host.json('presence');
  const closed = new Promise((resolve) => guest.ws.once('close', resolve));
  guest.ws.send(Buffer.alloc(40 * 1024));
  await closed;
  assert.deepEqual(await host.json('presence'), { type: 'presence', participants: 1 });
  assert.equal((await (await fetch(`${url.http}/rooms/health`)).json()).rooms, 1);
});
