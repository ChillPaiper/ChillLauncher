import { setText, setAttr } from './i18n.js';
import { toast } from './toast.js';
import { getActiveAccount, fetchAvatarHtml } from './accounts.js';
import { renderRoomMembers } from './room-members.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const modal = document.getElementById('modal-rooms');
const openButton = document.getElementById('btn-rooms');
const closeButton = document.getElementById('rooms-close');
const sidebarState = document.getElementById('rooms-sidebar-state');
const idlePanel = document.getElementById('rooms-idle');
const activePanel = document.getElementById('rooms-active');
const codeInput = document.getElementById('room-code-input');
const createButton = document.getElementById('room-create');
const joinButton = document.getElementById('room-join');
const leaveButton = document.getElementById('room-leave');
const copyButton = document.getElementById('room-copy');
const copyAddressButton = document.getElementById('room-copy-address');
const playButton = document.getElementById('room-play');
const codeLabel = document.getElementById('rooms-code');
const localConnectPanel = document.getElementById('rooms-local-connect');
const localAddressLabel = document.getElementById('rooms-local-address');
const localAddressHint = document.getElementById('rooms-local-hint');
const roleLabel = document.getElementById('rooms-role');
const participantLabel = document.getElementById('rooms-participants');
const hintLabel = document.getElementById('rooms-active-hint');
const transportLabel = document.getElementById('rooms-transport');
const hostGuide = document.getElementById('rooms-host-guide');
const fallbackPanel = document.getElementById('rooms-radmin');
const errorLabel = document.getElementById('rooms-error');

let currentRoom = null;
let connecting = false;
let busy = false;
let leaving = false;
let statusReadGeneration = 0;
let lastStatusError = null;
function updateTransport(status) {
  if (!transportLabel) return;
  const directCount = Number(status?.directPeers || 0);
  setText(transportLabel, status?.state === 'reconnecting' ? 'Восстанавливаем связь с сервером…'
    : status?.state !== 'connected' ? 'Подготавливаем виртуальную сеть…'
    : status.transport === 'direct' ? 'Прямое соединение'
    : status.transport === 'mixed' ? `Прямое соединение: ${directCount} · остальные через сервер`
    : 'Соединение через сервер');
  transportLabel.classList.toggle('is-direct', status?.transport === 'direct');
  fallbackPanel?.classList.add('hidden');
}

function updateSidebarIndicator() {
  const active = Boolean(currentRoom) || connecting;
  const hasError = !errorLabel.classList.contains('hidden');
  const rawCount = Number(currentRoom?.participants);
  const participants = currentRoom ? (Number.isInteger(rawCount) && rawCount > 0 ? rawCount : 1) : null;
  sidebarState.classList.toggle('is-active', active);
  sidebarState.classList.toggle('is-error', hasError && !currentRoom);
  sidebarState.classList.toggle('hidden', participants === null && !hasError);
  setText(sidebarState, participants ?? (hasError ? '!' : ''));
  setAttr(openButton, 'aria-label', hasError
    ? 'Комнаты: требуется внимание'
    : currentRoom ? `Комнаты, игроков: ${participants}` : connecting ? 'Комнаты: подключение' : 'Комнаты');
}

function showError(message, notifyWhenHidden = false) {
  setText(errorLabel, String(message || 'Не удалось выполнить действие. Попробуй ещё раз.'));
  errorLabel.classList.remove('hidden');
  updateSidebarIndicator();
  if (notifyWhenHidden && modal.classList.contains('hidden')) toast(errorLabel.textContent, 'error', 8000);
}

function clearError() {
  setText(errorLabel, '');
  errorLabel.classList.add('hidden');
  updateSidebarIndicator();
}

function syncStatusError(status) {
  const rawError = typeof status?.error === 'string' ? status.error.trim() : '';
  let message = rawError;
  if (!rawError && (status?.state === 'error' || status?.state === 'disconnected')) {
    message = 'Соединение с комнатой завершено. Можно войти снова.';
  }

  if (!message) {
    lastStatusError = null;
    clearError();
    return;
  }
  const isNewError = message !== lastStatusError;
  lastStatusError = message;
  showError(message, isNewError);
}

function setBusy(value) {
  busy = value;
  modal.setAttribute('aria-busy', value ? 'true' : 'false');
  createButton.disabled = value;
  joinButton.disabled = value;
  leaveButton.disabled = value;
  codeInput.disabled = value;
}

function roomFromStatus(status) {
  if (!status || (status.state && !['connected', 'reconnecting'].includes(status.state))
    || !['host', 'guest'].includes(status.mode) || typeof status.code !== 'string' || !status.code) return null;
  return {
    mode: status.mode,
    code: status.code,
    participants: status.participants,
    localAddress: typeof status.localAddress === 'string' ? status.localAddress : null,
  };
}

function isConnecting(status) {
  return status?.state === 'connecting' && ['host', 'guest'].includes(status.mode);
}

function participantText(value) {
  const count = Array.isArray(value) ? value.length : Number(value);
  if (!Number.isInteger(count) || count < 0) return '';
  return `Участников: ${count}`;
}

function formatInviteCode(code) {
  return code;
}

function render(status) {
  currentRoom = roomFromStatus(status);
  renderRoomMembers(document.getElementById('rooms-members'), status?.members);
  connecting = isConnecting(status);
  updateTransport(status);
  syncStatusError(status);
  const active = Boolean(currentRoom) || connecting;
  idlePanel.classList.toggle('hidden', active);
  activePanel.classList.toggle('hidden', !active);
  openButton.classList.toggle('is-active', active);
  if (!active) {
    setText(codeLabel, '—');
    hostGuide.classList.add('hidden');
    copyButton.disabled = true;
    localConnectPanel.classList.add('hidden');
    setText(localAddressLabel, '');
    copyAddressButton.disabled = true;
    fallbackPanel?.classList.add('hidden');
    return;
  }

  const isHost = status.mode === 'host';
  hostGuide.classList.toggle('hidden', !isHost || connecting);
  setText(roleLabel, connecting ? 'Подключаем комнату…' : isHost ? 'Ты хозяин комнаты' : 'Ты в комнате друга');
  setText(participantLabel, connecting ? '' : participantText(currentRoom.participants));
  participantLabel.classList.toggle('hidden', !participantLabel.textContent);
  setText(codeLabel, status.code ? formatInviteCode(status.code) : 'Ожидаем код…');
  copyButton.disabled = connecting;
  setText(hintLabel, status.state === 'reconnecting'
    ? 'Связь прервалась. Восстанавливаем ту же комнату: код и виртуальный адрес сохраняются.'
    : connecting
    ? 'Получаем код комнаты. Игровое соединение настроится автоматически.'
    : isHost
    ? 'Отправь код друзьям. В Minecraft открой мир для сети или запусти локальный сервер. Лаунчер найдёт открытый мир автоматически.'
    : 'Соединение готово. Выбери ту же версию Minecraft, что у друга, и запускай игру.');
  playButton.classList.toggle('hidden', isHost || connecting);
  playButton.disabled = !currentRoom?.localAddress || status.state === 'reconnecting';
  fallbackPanel?.classList.add('hidden');
  const localAddress = !isHost && currentRoom?.localAddress;
  const waitingForWorld = !isHost && currentRoom && !localAddress && !connecting;
  if (waitingForWorld) setText(hintLabel, 'Ждём, пока хозяин откроет мир для сети или запустит сервер.');
  localConnectPanel.classList.toggle('hidden', !localAddress);
  setText(localAddressLabel, localAddress || '');
  if (localAddressHint && localAddress) {
    setText(localAddressHint, 'Адрес открытого мира найден автоматически. Если Minecraft уже открыт: Сетевая игра → Прямое подключение.');
  }
  copyAddressButton.disabled = !localAddress;
}

function openModal() {
  modal.classList.remove('hidden');
  closeButton.focus();
}

function closeModal() {
  modal.classList.add('hidden');
  openButton.focus();
}

async function connectWithDeadline(command, args) {
  let timer;
  let timedOut = false;
  try {
    return await Promise.race([
      invoke(command, args),
      new Promise((_, reject) => {
        timer = setTimeout(() => {
          timedOut = true;
          reject(new Error('Соединение с сервером комнат не ответило за 30 секунд. Попробуй ещё раз.'));
        }, 30000);
      }),
    ]);
  } catch (error) {
    if (timedOut) {
      leaving = true;
      try { await invoke('vpn_room_leave'); } catch (_) {}
      finally { leaving = false; render(null); }
    }
    throw error;
  } finally {
    clearTimeout(timer);
  }
}

async function roomIdentity() {
  const account = getActiveAccount();
  if (!account) throw new Error('Выбери аккаунт перед входом в комнату');
  let avatar = '';
  try {
    const html = await Promise.race([fetchAvatarHtml(account), new Promise(resolve => setTimeout(() => resolve(''), 4000))]);
    const template = document.createElement('template');
    template.innerHTML = html;
    const source = template.content.querySelector('img')?.getAttribute('src');
    if (source?.startsWith('data:image/png;base64,')) {
      const img = new Image();
      const loaded = new Promise(resolve => { img.onload = () => resolve(true); img.onerror = () => resolve(false); });
      img.src = source;
      if (await loaded) {
        const canvas = document.createElement('canvas'); canvas.width = 8; canvas.height = 8;
        const context = canvas.getContext('2d'); context.imageSmoothingEnabled = false;
        context.drawImage(img, 0, 0, 8, 8); avatar = canvas.toDataURL('image/png');
        if (avatar.length > 2048) avatar = '';
      }
    }
  } catch (_) {}
  return { accountUuid: account.uuid, avatar };
}

async function createRoom() {
  if (busy) return;
  statusReadGeneration += 1;
  const generation = statusReadGeneration;
  clearError();
  setBusy(true);
  try {
    const status = await connectWithDeadline('vpn_room_create', await roomIdentity());
    if (generation !== statusReadGeneration) return;
    if (!roomFromStatus(status) && !isConnecting(status)) throw new Error('Сервис комнат вернул неполный ответ.');
    const wasConnected = Boolean(currentRoom);
    render(status);
    if (isConnecting(status)) toast('Подключаем комнату…', 'info');
    else if (!wasConnected) toast('Комната создана. Поделись кодом с друзьями.', 'success');
  } catch (error) {
    showError(`Не удалось создать комнату: ${error}`, true);
  } finally {
    setBusy(false);
  }
}

async function joinRoom() {
  if (busy) return;
  statusReadGeneration += 1;
  const generation = statusReadGeneration;
  clearError();
  const code = codeInput.value.trim();
  if (!code) {
    showError('Введи код, который прислал друг.');
    codeInput.focus();
    return;
  }
  setBusy(true);
  try {
    const status = await connectWithDeadline('vpn_room_join', { code, ...await roomIdentity() });
    if (generation !== statusReadGeneration) return;
    if ((!roomFromStatus(status) && !isConnecting(status)) || status.mode !== 'guest') {
      throw new Error('Не удалось получить адрес подключения к комнате.');
    }
    const wasConnected = Boolean(currentRoom);
    render(status);
    if (isConnecting(status)) toast('Подключаемся к комнате…', 'info');
    else if (!wasConnected) toast('Ты в комнате. Теперь можно запускать игру.', 'success');
  } catch (error) {
    showError(`Не удалось войти в комнату: ${error}`, true);
  } finally {
    setBusy(false);
  }
}

async function leaveRoom() {
  if (busy || (!currentRoom && !connecting)) return;
  statusReadGeneration += 1;
  clearError();
  setBusy(true);
  leaving = true;
  try {
    await invoke('vpn_room_leave');
    render(null);
    toast('Ты вышел из комнаты.', 'info');
  } catch (error) {
    showError(`Не удалось выйти из комнаты: ${error}`, true);
  } finally {
    leaving = false;
    setBusy(false);
  }
}

async function copyCode() {
  if (!currentRoom?.code) return;
  try {
    await navigator.clipboard.writeText(currentRoom.code);
    toast('Код комнаты скопирован.', 'success');
  } catch (_) {
    // The displayed code remains selectable when clipboard access is disabled.
    toast('Выдели код комнаты и скопируй его вручную.', 'info');
    const selection = window.getSelection();
    const range = document.createRange();
    range.selectNodeContents(codeLabel);
    selection.removeAllRanges();
    selection.addRange(range);
  }
}

async function copyLocalAddress() {
  if (!currentRoom?.localAddress) return;
  try {
    await navigator.clipboard.writeText(currentRoom.localAddress);
    toast('Адрес подключения скопирован.', 'success');
  } catch (_) {
    toast('Выдели адрес и скопируй его вручную.', 'info');
    const selection = window.getSelection();
    const range = document.createRange();
    range.selectNodeContents(localAddressLabel);
    selection.removeAllRanges();
    selection.addRange(range);
  }
}

export function initRooms({ onPlay, supported = true }) {
  if (!modal || !openButton) return;
  openButton.addEventListener('click', openModal);
  closeButton.addEventListener('click', closeModal);
  modal.addEventListener('click', (event) => {
    if (event.target === modal) closeModal();
  });
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && !modal.classList.contains('hidden')) closeModal();
  });
  if (!supported) {
    idlePanel.classList.add('hidden');
    activePanel.classList.add('hidden');
    modal.querySelector('.rooms-lede').classList.add('hidden');
    modal.querySelectorAll('.rooms-footnote').forEach(el => el.classList.add('hidden'));
    document.getElementById('rooms-unavailable').classList.remove('hidden');
    createButton.disabled = true;
    joinButton.disabled = true;
    codeInput.disabled = true;
    setAttr(openButton, 'title', 'Комнаты недоступны на этой платформе');
    return;
  }
  createButton.addEventListener('click', createRoom);
  joinButton.addEventListener('click', joinRoom);
  leaveButton.addEventListener('click', leaveRoom);
  copyButton.addEventListener('click', copyCode);
  copyAddressButton.addEventListener('click', copyLocalAddress);
  codeInput.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') joinRoom();
  });
  playButton.addEventListener('click', () => {
    if (!currentRoom?.localAddress || busy) return;
    const address = currentRoom.localAddress;
    closeModal();
    onPlay(address);
  });

  render(null);
  listen('vpn-room-status', ({ payload }) => {
    statusReadGeneration += 1;
    const hadRoom = Boolean(currentRoom) || connecting;
    const wasConnected = Boolean(currentRoom);
    render(payload);
    if (!wasConnected && currentRoom && !payload?.error) {
      toast(currentRoom.mode === 'host' ? 'Комната готова. Поделись кодом с друзьями.' : 'Соединение готово. Запускай игру.', 'success');
    }
    if (!currentRoom && !connecting && hadRoom && !leaving && !payload?.error) {
      showError('Соединение с комнатой завершено. Можно создать комнату или войти снова.', true);
    }
  });
  const generation = statusReadGeneration;
  invoke('vpn_room_status').then((status) => {
    if (generation !== statusReadGeneration) return;
    render(status);
  }).catch((error) => {
    console.warn('Unable to restore room status:', error);
  });
}
