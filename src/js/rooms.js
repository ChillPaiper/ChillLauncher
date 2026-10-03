import { toast } from './toast.js';
import { getSelectedVersion } from './versions.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const modal = document.getElementById('modal-rooms');
const openButton = document.getElementById('btn-rooms');
const closeButton = document.getElementById('rooms-close');
const sidebarState = document.getElementById('rooms-sidebar-state');
const idlePanel = document.getElementById('rooms-idle');
const activePanel = document.getElementById('rooms-active');
const portInput = document.getElementById('room-port');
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
const hostSettingsLabel = document.getElementById('rooms-host-settings');
const hostGuide = document.getElementById('rooms-host-guide');
const guideLegacy = document.getElementById('rooms-guide-legacy');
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
  transportLabel.textContent = status?.state === 'reconnecting' ? 'Восстанавливаем связь с сервером…'
    : status?.state !== 'connected' ? 'Подготавливаем виртуальную сеть…'
    : status.transport === 'direct' ? 'Прямое соединение'
    : status.transport === 'mixed' ? `Прямое соединение: ${directCount} · остальные через сервер`
    : 'Соединение через сервер';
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
  sidebarState.textContent = participants ?? (hasError ? '!' : '');
  openButton.setAttribute('aria-label', hasError
    ? 'Комнаты: требуется внимание'
    : currentRoom ? `Комнаты, игроков: ${participants}` : connecting ? 'Комнаты: подключение' : 'Комнаты');
}

function showError(message, notifyWhenHidden = false) {
  errorLabel.textContent = String(message || 'Не удалось выполнить действие. Попробуй ещё раз.');
  errorLabel.classList.remove('hidden');
  updateSidebarIndicator();
  if (notifyWhenHidden && modal.classList.contains('hidden')) toast(errorLabel.textContent, 'error', 8000);
}

function clearError() {
  errorLabel.textContent = '';
  errorLabel.classList.add('hidden');
  updateSidebarIndicator();
}

function syncStatusError(status) {
  const rawError = typeof status?.error === 'string' ? status.error.trim() : '';
  let message = rawError;
  if (rawError && status.state === 'connected' && status.mode === 'guest'
    && /Мир не открыт на порту|Мир не ответил на порту/i.test(rawError)) {
    message = `${rawError}. Попроси хозяина открыть мир для сети и указать в комнате порт из чата Minecraft.`;
  } else if (!rawError && (status?.state === 'error' || status?.state === 'disconnected')) {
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
  portInput.disabled = value;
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
    hostPort: Number.isInteger(status.hostPort) ? status.hostPort : null,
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

function usesRandomLanPort(versionId) {
  const match = /^1\.(\d+)(?:\.(\d+))?$/.exec(versionId || '');
  if (!match) return false;
  const minor = Number(match[1]);
  const patch = Number(match[2] || 0);
  return minor < 19 || (minor === 19 && patch < 3);
}

function render(status) {
  currentRoom = roomFromStatus(status);
  connecting = isConnecting(status);
  updateTransport(status);
  syncStatusError(status);
  const active = Boolean(currentRoom) || connecting;
  idlePanel.classList.toggle('hidden', active);
  activePanel.classList.toggle('hidden', !active);
  openButton.classList.toggle('is-active', active);
  if (!active) {
    codeLabel.textContent = '—';
    hostSettingsLabel.textContent = '';
    hostSettingsLabel.classList.add('hidden');
    hostGuide.classList.add('hidden');
    copyButton.disabled = true;
    localConnectPanel.classList.add('hidden');
    localAddressLabel.textContent = '';
    copyAddressButton.disabled = true;
    fallbackPanel?.classList.add('hidden');
    return;
  }

  const isHost = status.mode === 'host';
  hostSettingsLabel.classList.toggle('hidden', connecting);
  hostSettingsLabel.textContent = !connecting
    ? `Порт Minecraft у хозяина: ${currentRoom.hostPort ?? '—'}`
    : '';
  hostGuide.classList.toggle('hidden', !isHost || connecting);
  if (isHost && !connecting) {
    guideLegacy.classList.toggle('hidden', !usesRandomLanPort(getSelectedVersion()?.id));
  }
  roleLabel.textContent = connecting ? 'Подключаем комнату…' : isHost ? 'Ты хозяин комнаты' : 'Ты в комнате друга';
  participantLabel.textContent = connecting ? '' : participantText(currentRoom.participants);
  participantLabel.classList.toggle('hidden', !participantLabel.textContent);
  codeLabel.textContent = status.code ? formatInviteCode(status.code) : 'Ожидаем код…';
  copyButton.disabled = connecting;
  hintLabel.textContent = status.state === 'reconnecting'
    ? 'Связь прервалась. Восстанавливаем ту же комнату: код, виртуальный адрес и порт Minecraft сохраняются.'
    : connecting
    ? 'Получаем код комнаты. Игровое соединение настроится автоматически.'
    : isHost
    ? `Отправь код друзьям. В Minecraft открой мир для сети и проверь, что его порт совпадает с портом комнаты ${currentRoom.hostPort ?? '—'}.`
    : 'Соединение готово. Выбери ту же версию Minecraft, что у друга, и запускай игру.';
  playButton.classList.toggle('hidden', isHost || connecting);
  playButton.disabled = !currentRoom?.localAddress || status.state === 'reconnecting';
  fallbackPanel?.classList.add('hidden');
  const localAddress = !isHost && currentRoom?.localAddress;
  localConnectPanel.classList.toggle('hidden', !localAddress);
  localAddressLabel.textContent = localAddress || '';
  if (localAddressHint && localAddress) {
    localAddressHint.textContent = 'Адрес хозяина в виртуальной сети комнаты. Если Minecraft уже открыт: Сетевая игра → Прямое подключение. Порт совпадает с портом мира у хозяина.';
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

async function createRoom() {
  if (busy) return;
  statusReadGeneration += 1;
  const generation = statusReadGeneration;
  clearError();
  const port = Number(portInput.value);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    showError('Введи порт от 1 до 65535. Minecraft показывает порт открытого мира в чате.');
    portInput.focus();
    return;
  }
  setBusy(true);
  try {
    const status = await connectWithDeadline('vpn_room_create', { port });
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
    const status = await connectWithDeadline('vpn_room_join', { code });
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

export function initRooms({ onPlay }) {
  if (!modal || !openButton) return;
  openButton.addEventListener('click', openModal);
  closeButton.addEventListener('click', closeModal);
  modal.addEventListener('click', (event) => {
    if (event.target === modal) closeModal();
  });
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && !modal.classList.contains('hidden')) closeModal();
  });
  createButton.addEventListener('click', createRoom);
  joinButton.addEventListener('click', joinRoom);
  leaveButton.addEventListener('click', leaveRoom);
  copyButton.addEventListener('click', copyCode);
  copyAddressButton.addEventListener('click', copyLocalAddress);
  codeInput.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') joinRoom();
  });
  portInput.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') createRoom();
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
