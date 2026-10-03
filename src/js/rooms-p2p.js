// WebRTC carries Minecraft's TCP frames directly. The room WebSocket is only
// used for signaling and channel control; it never carries game bytes.
const ICE_SERVERS = [{ urls: 'stun:stun.cloudflare.com:3478' }];
const MAX_BUFFERED_BYTES = 1024 * 1024;

function encodeFrame(bytes) {
  let text = '';
  for (const byte of bytes) text += String.fromCharCode(byte);
  return btoa(text);
}

function decodeFrame(text) {
  const binary = atob(text);
  return Uint8Array.from(binary, (character) => character.charCodeAt(0));
}

export function createRoomP2P({ invoke, onChange }) {
  const peers = new Map();
  const earlyCandidates = new Map();
  let roomKey = '';
  let mode = '';
  let failed = false;

  function report() {
    onChange([...peers.values()].filter((peer) => peer.serverReady).length,
      Boolean(window.RTCPeerConnection), failed);
  }

  function sendSignal(peerId, signal) {
    return invoke('room_signal', { peerId: mode === 'host' ? peerId : null, signal });
  }

  function sendState(peerId, ready) {
    return invoke('room_p2p_state', { peerId: mode === 'host' ? peerId : null, ready });
  }

  function disposePeer(peerId, notify = true) {
    const peer = peers.get(peerId);
    if (!peer) return;
    peers.delete(peerId);
    if (mode === 'guest') failed = true;
    if (peer.timer) clearTimeout(peer.timer);
    peer.ready = false;
    try { peer.channel?.close(); } catch (_) {}
    try { peer.connection.close(); } catch (_) {}
    if (notify && roomKey) sendState(peerId, false).catch(() => {});
    report();
  }

  function reset() {
    for (const peerId of [...peers.keys()]) disposePeer(peerId, false);
    roomKey = '';
    mode = '';
    failed = false;
    earlyCandidates.clear();
    report();
  }

  function attachChannel(peer, channel) {
    peer.channel = channel;
    channel.binaryType = 'arraybuffer';
    channel.onopen = async () => {
      if (peers.get(peer.id) !== peer) return;
      peer.ready = true;
      try {
        await sendState(peer.id, true);
        if (peers.get(peer.id) !== peer || channel.readyState !== 'open') return;
        report();
      } catch (_) { disposePeer(peer.id); }
    };
    channel.onclose = () => disposePeer(peer.id);
    channel.onerror = () => disposePeer(peer.id);
    channel.onmessage = (event) => {
      // Preserve TCP byte order even though invoke() is asynchronous.
      peer.inbound = peer.inbound.then(async () => {
        if (peers.get(peer.id) !== peer || !peer.ready) return;
        const bytes = event.data instanceof ArrayBuffer
          ? new Uint8Array(event.data) : new Uint8Array(await event.data.arrayBuffer());
        await invoke('room_p2p_frame', { peerId: peer.id, data: encodeFrame(bytes) });
      }).catch(() => disposePeer(peer.id));
    };
  }

  function makePeer(peerId) {
    if (!roomKey || !window.RTCPeerConnection) return null;
    disposePeer(peerId);
    const connection = new window.RTCPeerConnection({ iceServers: ICE_SERVERS });
    const peer = { id: peerId, connection, channel: null, ready: false, serverReady: false,
      candidates: [], inbound: Promise.resolve(), timer: null };
    if (mode === 'guest') failed = false;
    peer.candidates.push(...(earlyCandidates.get(peerId) || []));
    earlyCandidates.delete(peerId);
    peers.set(peerId, peer);
    connection.onicecandidate = ({ candidate }) => {
      if (candidate?.candidate && peers.get(peerId) === peer) {
        sendSignal(peerId, { kind: 'candidate', candidate: candidate.candidate,
          sdpMid: candidate.sdpMid, sdpMLineIndex: candidate.sdpMLineIndex }).catch(() => disposePeer(peerId));
      }
    };
    connection.ondatachannel = ({ channel }) => attachChannel(peer, channel);
    connection.onconnectionstatechange = () => {
      if (connection.connectionState === 'failed' || connection.connectionState === 'closed') disposePeer(peerId);
      if (connection.connectionState === 'disconnected' && !peer.timer) {
        peer.timer = setTimeout(() => {
          peer.timer = null;
          if (connection.connectionState === 'disconnected') disposePeer(peerId);
        }, 8000);
      }
    };
    // An unreachable peer should not leave unused ICE resources running forever.
    peer.timer = setTimeout(() => {
      peer.timer = null;
      if (!peer.ready) disposePeer(peerId);
    }, 20000);
    return peer;
  }

  async function startGuest() {
    if (peers.has('host')) return;
    const peer = makePeer('host');
    if (!peer) return;
    try {
      attachChannel(peer, peer.connection.createDataChannel('minecraft', { ordered: true }));
      const offer = await peer.connection.createOffer();
      await peer.connection.setLocalDescription(offer);
      await sendSignal('host', { kind: 'offer', sdp: offer.sdp });
    } catch (_) { disposePeer('host'); }
  }

  async function flushCandidates(peer) {
    for (const candidate of peer.candidates.splice(0)) {
      await peer.connection.addIceCandidate(candidate);
    }
  }

  async function receiveSignal({ peerId, signal }) {
    if (!roomKey || !signal || typeof peerId !== 'string') return;
    if (mode === 'guest' && peerId !== 'host') return;
    if (mode === 'host' && peerId === 'host') return;
    try {
      if (signal.kind === 'offer' && mode === 'host') {
        const peer = makePeer(peerId);
        if (!peer) return;
        await peer.connection.setRemoteDescription({ type: 'offer', sdp: signal.sdp });
        await flushCandidates(peer);
        const answer = await peer.connection.createAnswer();
        await peer.connection.setLocalDescription(answer);
        await sendSignal(peerId, { kind: 'answer', sdp: answer.sdp });
      } else if (signal.kind === 'answer' && mode === 'guest') {
        const peer = peers.get(peerId);
        if (!peer) return;
        await peer.connection.setRemoteDescription({ type: 'answer', sdp: signal.sdp });
        await flushCandidates(peer);
      } else if (signal.kind === 'candidate' && typeof signal.candidate === 'string') {
        const peer = peers.get(peerId);
        const candidate = { candidate: signal.candidate, sdpMid: signal.sdpMid,
          sdpMLineIndex: signal.sdpMLineIndex };
        if (!peer) {
          const pending = earlyCandidates.get(peerId) || [];
          if (pending.length < 32) pending.push(candidate);
          earlyCandidates.set(peerId, pending);
          return;
        }
        if (peer.connection.remoteDescription) await peer.connection.addIceCandidate(candidate);
        else peer.candidates.push(candidate);
      }
    } catch (_) { disposePeer(peerId); }
  }

  function setRoom(status) {
    const key = status?.state === 'connected' && status.code && status.mode
      ? `${status.mode}:${status.code}` : '';
    if (key === roomKey) return;
    reset();
    if (!key) return;
    roomKey = key;
    mode = status.mode;
    if (mode === 'guest') void startGuest();
    report();
  }

  function sendOutbound({ peerId, data }) {
    const peer = peers.get(peerId);
    if (!peer?.serverReady || peer.channel?.readyState !== 'open') {
      disposePeer(peerId);
      return;
    }
    try {
      const bytes = decodeFrame(data);
      if (peer.channel.bufferedAmount + bytes.length > MAX_BUFFERED_BYTES) {
        disposePeer(peerId);
        return;
      }
      peer.channel.send(bytes);
    } catch (_) { disposePeer(peerId); }
  }

  report();
  return {
    setRoom, receiveSignal, sendOutbound,
    markReady(peerId) {
      const peer = peers.get(peerId);
      if (peer) { peer.serverReady = true; failed = false; report(); }
    },
    markLost(peerId) { disposePeer(peerId, false); },
    removePeer: (peerId) => disposePeer(peerId, false), reset,
  };
}
