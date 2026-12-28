import { setText } from './i18n.js';
import { toast } from './toast.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const platformSelect = document.getElementById('server-platform');
const versionSelect = document.getElementById('server-version');
const cpuSelect = document.getElementById('server-cpu');
const onlineSelect = document.getElementById('server-online-mode');
const stateLabel = document.getElementById('server-state');
const installButton = document.getElementById('server-install');
const startButton = document.getElementById('server-start');
let selectionGeneration = 0;
let currentStatus = null;
let syncingOnlineMode = false;

function gameDir() {
  return localStorage.getItem('game_dir') || '';
}

export function getServerPlatform() { return platformSelect?.value || 'paper'; }
export function getServerMinecraftVersion() { return versionSelect?.value || ''; }
export function getSelectedServerId() {
  const platform = getServerPlatform();
  const version = getServerMinecraftVersion();
  return /^(paper|purpur|vanilla|spigot|craftbukkit)$/.test(platform) && /^[A-Za-z0-9.]{1,40}$/.test(version)
    ? `${platform}-${version}` : null;
}
export function isServerInstalled() { return !!currentStatus?.installed; }

function emitSelection() {
  window.dispatchEvent(new CustomEvent('server-selection-change'));
}

function refreshCpuChoices(status) {
  const count = status?.cpuAvailable || navigator.hardwareConcurrency || 1;
  if (cpuSelect.options.length !== count + 1) {
    const auto = cpuSelect.options[0];
    cpuSelect.replaceChildren(auto, ...Array.from({ length: count }, (_, i) => new Option(String(i + 1), String(i + 1))));
  }
  const id = getSelectedServerId();
  const saved = id && Number(localStorage.getItem('server_cpu_' + id));
  cpuSelect.value = Number.isInteger(saved) && saved > 0 && saved <= count ? String(saved) : '0';
  cpuSelect.disabled = !id;
}

function syncOnlineMode(status) {
  if (!onlineSelect) return;
  const id = getSelectedServerId();
  const saved = id ? localStorage.getItem('server_online_mode_' + id) : null;
  const value = status?.hasProperties
    ? String(status.onlineMode !== false)
    : (saved === 'false' || saved === 'true' ? saved : String(status?.onlineMode ?? true));
  syncingOnlineMode = true;
  if (onlineSelect.value !== value) {
    onlineSelect.value = value;
    onlineSelect.dispatchEvent(new Event('change', { bubbles: true }));
  }
  syncingOnlineMode = false;
  onlineSelect.disabled = !id || !!status?.running;
}

function setStatus(status) {
  currentStatus = status;
  refreshCpuChoices(status);
  syncOnlineMode(status);
  if (!status) {
    setText(stateLabel, 'Выберите версию');
  } else {
    setText(stateLabel, status.running ? 'Сервер работает' : status.installed ? 'Установлен' : 'Не установлен');
  }
  startButton.disabled = !status?.installed || !!status?.running;
  setText(startButton, status?.running ? 'Сервер работает в терминале' : 'Запустить сервер');
  installButton.disabled = !getSelectedServerId() || !!status?.installed || !!status?.running;
  setText(installButton, ['spigot', 'craftbukkit'].includes(getServerPlatform()) ? 'Импортировать JAR' : 'Установить сервер');
  const eula = document.getElementById('server-eula-wrap');
  eula.classList.toggle('hidden', !status?.installed || !!status?.eulaAccepted);
  document.getElementById('server-eula').checked = Boolean(status?.eulaAccepted);
}

export async function refreshServerStatus() {
  const id = getSelectedServerId();
  const generation = selectionGeneration;
  if (!id || !gameDir()) { setStatus(null); return; }
  try {
    const status = await invoke('server_status', { gameDir: gameDir(), serverId: id });
    if (generation === selectionGeneration && id === getSelectedServerId()) setStatus(status);
  } catch (error) {
    if (generation !== selectionGeneration || id !== getSelectedServerId()) return;
    setStatus(null);
    setText(stateLabel, String(error));
  }
}

async function loadVersions() {
  const generation = ++selectionGeneration;
  const platform = getServerPlatform();
  setText(document.getElementById('server-help'), platform === 'vanilla'
    ? 'Vanilla не поддерживает плагины. Для плагинов выбери Paper, Purpur, Spigot или CraftBukkit.'
    : 'Выбери ядро и версию. Плагины ставятся только на этот сервер.');
  const ram = document.getElementById('server-ram');
  if (ram && ram.dataset.engine !== platform) {
    ram.value = localStorage.getItem('server_ram_' + platform) || (platform === 'vanilla' ? '2048' : '1536');
    if (!ram.value) ram.value = '2048';
    ram.dataset.engine = platform;
    ram.dispatchEvent(new Event('change', { bubbles: true }));
  }
  const previous = versionSelect.value || localStorage.getItem(`server_version_${platform}`) || document.getElementById('version-select')?.value;
  versionSelect.replaceChildren();
  const pending = document.createElement('option');
  setText(pending, 'Загрузка версий...');
  pending.value = '';
  versionSelect.appendChild(pending);
  setStatus(null);
  emitSelection();
  let versions = [];
  if (['paper', 'purpur', 'vanilla'].includes(platform)) {
    try {
      versions = await invoke('server_versions', { platform });
    } catch (error) {
      toast(`Не удалось загрузить версии ${platform}: ${error}`, 'warning');
    }
  }
  if (generation !== selectionGeneration) return;
  versionSelect.replaceChildren();
  // BuildTools distributions have no public binary catalog. Use the game version list for import.
  if (versions.length === 0 && ['spigot', 'craftbukkit'].includes(platform)) {
    versions = [...document.querySelectorAll('#version-select option')].map(option => option.value).filter(Boolean);
  }
  for (const version of [...new Set(versions)]) {
    if (!/^[A-Za-z0-9.]{1,40}$/.test(version)) continue;
    const option = document.createElement('option');
    option.value = version;
    setText(option, version);
    versionSelect.appendChild(option);
  }
  if (versionSelect.options.length === 0) {
    const empty = document.createElement('option');
    empty.value = '';
    setText(empty, 'Версии недоступны');
    versionSelect.appendChild(empty);
  }
  if (previous && [...versionSelect.options].some(option => option.value === previous)) versionSelect.value = previous;
  if (!versionSelect.value && versionSelect.options.length) versionSelect.selectedIndex = 0;
  setText(document.getElementById('server-platform-note'), ['spigot', 'craftbukkit'].includes(platform)
    ? 'Spigot и CraftBukkit нужно собрать через официальный BuildTools, затем выбрать полученный JAR. Bukkit — API, его отдельного серверного JAR нет.'
    : platform === 'vanilla'
      ? 'Официальный сервер Mojang без плагинов. Для Vanilla ориентируйся на 2–2,5 ГБ кучи плюс память JVM. Создаётся отдельная папка мира.'
      : 'Стабильная сборка из официального каталога. Для слабого ПК начни с 1,5 ГБ на 1–2 игроков плюс память JVM.');
  await refreshServerStatus();
  emitSelection();
}

export function initServerPanel() {
  if (!platformSelect || !versionSelect) return;
  cpuSelect.addEventListener('change', () => {
    const id = getSelectedServerId();
    if (id) localStorage.setItem('server_cpu_' + id, cpuSelect.value);
  });
  onlineSelect?.addEventListener('change', async () => {
    if (syncingOnlineMode) return;
    const id = getSelectedServerId();
    if (!id) return;
    const onlineMode = onlineSelect.value === 'true';
    localStorage.setItem('server_online_mode_' + id, String(onlineMode));
    if (currentStatus?.installed && !currentStatus?.running && gameDir()) {
      try {
        await invoke('server_set_online_mode', { gameDir: gameDir(), serverId: id, onlineMode });
        toast(onlineMode ? 'Включён режим лицензии (online-mode=true)' : 'Включён пиратский режим (online-mode=false)', 'success');
      } catch (error) {
        toast(`Не удалось сохранить режим входа: ${error}`, 'error');
        await refreshServerStatus();
      }
    }
  });
  document.getElementById('server-ram')?.addEventListener('change', event => {
    localStorage.setItem('server_ram_' + getServerPlatform(), event.target.value);
  });
  const saved = localStorage.getItem('server_platform');
  if (['paper', 'purpur', 'vanilla', 'spigot', 'craftbukkit'].includes(saved)) platformSelect.value = saved;
  platformSelect.addEventListener('change', () => {
    localStorage.setItem('server_platform', getServerPlatform());
    loadVersions();
  });
  versionSelect.addEventListener('change', async () => {
    localStorage.setItem(`server_version_${getServerPlatform()}`, getServerMinecraftVersion());
    setStatus(null);
    emitSelection();
    await refreshServerStatus();
    emitSelection();
  });
  window.addEventListener('settings-saved', refreshServerStatus);
  document.getElementById('server-open-folder')?.addEventListener('click', async () => {
    const serverId = getSelectedServerId();
    if (!serverId) return;
    try { await invoke('server_open_folder', { gameDir: gameDir(), serverId }); }
    catch (error) { toast(`Не удалось открыть папку сервера: ${error}`, 'error'); }
  });
  installButton.addEventListener('click', async () => {
    const serverId = getSelectedServerId();
    if (!serverId) return;
    installButton.disabled = true;
    setText(stateLabel, 'Установка...');
    try {
      if (['spigot', 'craftbukkit'].includes(getServerPlatform())) {
        const imported = await invoke('server_import', { gameDir: gameDir(), serverId });
        if (imported) toast('Серверный JAR импортирован', 'success');
      } else {
        await invoke('server_install', { gameDir: gameDir(), serverId });
        toast('Сервер установлен', 'success');
      }
    } catch (error) { toast(`Установка сервера: ${error}`, 'error'); }
    finally { await refreshServerStatus(); emitSelection(); }
  });
  startButton.addEventListener('click', async () => {
    const serverId = getSelectedServerId();
    if (!serverId) return;
    const ramMb = Number(document.getElementById('server-ram').value);
    const cpu = Number(cpuSelect.value);
    startButton.disabled = true;
    try {
      if (!currentStatus?.eulaAccepted) {
        if (!document.getElementById('server-eula').checked) throw new Error('Сначала прочитай и прими Minecraft EULA');
        await invoke('server_accept_eula', { gameDir: gameDir(), serverId });
      }
      const onlineMode = onlineSelect ? onlineSelect.value === 'true' : true;
      await invoke('server_start', { gameDir: gameDir(), serverId, ramMb, cpu, onlineMode });
      toast('Сервер запущен в отдельном терминале', 'success');
    } catch (error) { toast(`Запуск сервера: ${error}`, 'error'); }
    finally { await refreshServerStatus(); }
  });
  listen('server-exit', async ({ payload }) => {
    if (payload?.serverId !== getSelectedServerId()) return;
    await refreshServerStatus();
    if (payload.code !== 0) toast(`Сервер завершился с кодом ${payload.code ?? '?'}. Проверь логи в папке сервера.`, 'warning');
  });
  loadVersions();
}
