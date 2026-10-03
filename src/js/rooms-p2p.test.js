import test from 'node:test';
import assert from 'node:assert/strict';
import { createRoomP2P } from './rooms-p2p.js';

class FakeChannel {
  readyState = 'connecting';
  bufferedAmount = 0;
  sent = [];
  send(bytes) { this.sent.push(bytes); }
  close() { this.readyState = 'closed'; }
}

class FakeConnection {
  constructor() { FakeConnection.last = this; this.connectionState = 'new'; }
  createDataChannel() { this.channel = new FakeChannel(); return this.channel; }
  async createOffer() { return { type: 'offer', sdp: 'test-offer' }; }
  async createAnswer() { return { type: 'answer', sdp: 'test-answer' }; }
  async setLocalDescription(description) { this.localDescription = description; }
  async setRemoteDescription(description) { this.remoteDescription = description; }
  async addIceCandidate(candidate) { (this.addedCandidates ??= []).push(candidate); }
  close() { this.connectionState = 'closed'; }
}

test('guest offers a direct channel and closes it when its buffer fills', async () => {
  globalThis.window = { RTCPeerConnection: FakeConnection };
  const calls = [];
  const states = [];
  const p2p = createRoomP2P({
    invoke: async (name, args) => { calls.push({ name, args }); },
    onChange: (count) => states.push(count),
  });
  p2p.setRoom({ state: 'connected', mode: 'guest', code: 'TESTCODE' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(calls.find((call) => call.name === 'room_signal')?.args.signal.kind, 'offer');
  const channel = FakeConnection.last.channel;
  channel.readyState = 'open';
  await channel.onopen();
  assert.equal(calls.find((call) => call.name === 'room_p2p_state' && call.args.ready)?.args.ready, true);
  p2p.markReady('host');
  p2p.sendOutbound({ peerId: 'host', data: btoa(String.fromCharCode(1, 2, 3)) });
  assert.deepEqual([...channel.sent[0]], [1, 2, 3]);
  channel.bufferedAmount = 1024 * 1024;
  p2p.sendOutbound({ peerId: 'host', data: btoa(String.fromCharCode(4)) });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(channel.readyState, 'closed');
  assert.equal(calls.at(-1).name, 'room_p2p_state');
  assert.equal(calls.at(-1).args.ready, false);
  assert.deepEqual(states.slice(-2), [1, 0]);
  p2p.reset();
});

test('host answers the guest and applies an ICE candidate sent before the offer', async () => {
  globalThis.window = { RTCPeerConnection: FakeConnection };
  const calls = [];
  const states = [];
  const p2p = createRoomP2P({
    invoke: async (name, args) => { calls.push({ name, args }); },
    onChange: (count) => states.push(count),
  });
  p2p.setRoom({ state: 'connected', mode: 'host', code: 'TESTCODE' });
  const peerId = '00000000-0000-0000-0000-000000000001';
  await p2p.receiveSignal({ peerId, signal: { kind: 'candidate', candidate: 'candidate:1', sdpMid: '0', sdpMLineIndex: 0 } });
  await p2p.receiveSignal({ peerId, signal: { kind: 'offer', sdp: 'test-offer' } });
  const connection = FakeConnection.last;
  assert.equal(connection.remoteDescription.sdp, 'test-offer');
  assert.equal(connection.addedCandidates[0].candidate, 'candidate:1');
  assert.deepEqual(calls.find((call) => call.name === 'room_signal')?.args,
    { peerId, signal: { kind: 'answer', sdp: 'test-answer' } });
  const channel = new FakeChannel();
  connection.ondatachannel({ channel });
  channel.readyState = 'open';
  await channel.onopen();
  p2p.markReady(peerId);
  assert.equal(states.at(-1), 1);
  p2p.reset();
});
