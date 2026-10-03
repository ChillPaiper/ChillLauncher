// Checks the deployed TLS/WebSocket signaling path without sending game data.
import WebSocket from 'ws';

const url = process.argv[2] || 'wss://rooms.chillpaiper.ru/rooms';
const sockets = [];

async function connect() {
  const socket = new WebSocket(url, { perMessageDeflate: false });
  sockets.push(socket);
  const inbox = [];
  const waiters = [];
  socket.on('message', (raw, binary) => {
    if (binary) return;
    const message = JSON.parse(raw.toString());
    const index = waiters.findIndex((waiter) => waiter.type === message.type);
    if (index < 0) inbox.push(message);
    else {
      const waiter = waiters.splice(index, 1)[0];
      clearTimeout(waiter.timer);
      waiter.resolve(message);
    }
  });
  await new Promise((resolve, reject) => {
    socket.once('open', resolve);
    socket.once('error', reject);
    setTimeout(() => reject(new Error('WebSocket connection timed out')), 10000).unref();
  });
  return {
    socket,
    send: (message) => socket.send(JSON.stringify(message)),
    next: (type) => {
      const index = inbox.findIndex((message) => message.type === type);
      if (index >= 0) return Promise.resolve(inbox.splice(index, 1)[0]);
      return new Promise((resolve, reject) => {
        const waiter = { type, resolve, timer: null };
        waiter.timer = setTimeout(() => {
          waiters.splice(waiters.indexOf(waiter), 1);
          reject(new Error(`Timed out waiting for ${type}`));
        }, 10000);
        waiters.push(waiter);
      });
    },
  };
}

try {
  const host = await connect();
  host.send({ type: 'create' });
  const created = await host.next('created');
  const guest = await connect();
  guest.send({ type: 'join', code: created.code });
  const joined = await guest.next('joined');
  await host.next('peer-joined');
  guest.send({ type: 'signal', signal: { kind: 'offer', sdp: 'v=0' } });
  const offer = await host.next('signal');
  if (offer.peerId !== joined.peerId || offer.signal?.sdp !== 'v=0') {
    throw new Error('Offer was not routed to the host');
  }
  host.send({ type: 'signal', peerId: joined.peerId, signal: { kind: 'answer', sdp: 'v=0' } });
  const answer = await guest.next('signal');
  if (answer.peerId !== 'host' || answer.signal?.kind !== 'answer') {
    throw new Error('Answer was not routed to the guest');
  }
  guest.send({ type: 'p2p-state', ready: true });
  host.send({ type: 'p2p-state', peerId: joined.peerId, ready: true });
  await Promise.all([host.next('direct-ready'), guest.next('direct-ready')]);
  guest.send({ type: 'open', request: 'public-smoke' });
  const opened = await guest.next('opened');
  if (opened.transport !== 'direct') throw new Error('Game channel was not direct');
  await host.next('open');
  host.send({ type: 'ready', id: opened.id });
  await guest.next('ready');
  const gameFrame = Buffer.alloc(6);
  gameFrame[0] = 1;
  gameFrame.writeUInt32BE(opened.id, 1);
  gameFrame[5] = 42;
  guest.socket.send(gameFrame);
  const rejected = await guest.next('error');
  if (rejected.message !== 'Invalid channel frame') {
    throw new Error('Signaling server accepted a game-data frame');
  }
  console.log(`Public WSS signaling passed: ${url}; direct transport selected; game data rejected`);
} finally {
  for (const socket of sockets) socket.close();
}
