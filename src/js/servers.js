import { toast } from './toast.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const platformSelect = document.getElementById('server-platform');
const versionSelect = document.getElementById('server-version');
const stateLabel = document.getElementById('server-state');
const installButton = document.getElementById('server-install');
const startButton = document.getElementById('server-start');
let selectionGeneration = 0;
let currentStatus = null;

function gameDir() {
  return document.getElementById('game-dir-input')?.value?.trim() || localStorage.getItem('game_dir') || '';
}

export function getServerPlatform() { return platformSelect?.value || 'paper'; }
export function getServerMinecraftVersion() { return versionSelect?.value || ''; }
export function getSelectedServerId() {
  const platform = getServerPlatform();
  const version = getServerMinecraftVersion();
  return /^(paper|purpur|spigot|craftbukkit)$/.test(platform) && /^[A-Za-z0-9.]{1,40}$/.test(version)
    ? `${platform}-${version}` : null;
}
export function isServerInstalled() { return !!currentStatus?.installed; }

function emitSelection() {
  window.dispatchEvent(new CustomEvent('server-selection-change'));
}

function setStatus(status) {
  currentStatus = status;
  if (!status) {
    stateLabel.textContent = 'Выберите версию';
  } else {
    stateLabel.textContent = status.running ? 'Сервер работает' : status.installed ? 'Установлен' : 'Не установлен';
  }
  startButton.disabled = !status?.installed || !!status?.running;
  startButton.textContent = status?.running ? 'Сервер работает в терминале' : 'Запустить сервер';
  installButton.disabled = !getSelectedServerId() || !!status?.installed || !!status?.running;
  installButton.textContent = ['spigot', 'craftbukkit'].includes(getServerPlatform()) ? 'Импортировать JAR' : 'Установить сервер';
  const eula = document.getElementById('server-eula-wrap');
  eula.classList.toggle('hidden', !status?.installed || !!status?.eulaAccepted);
  if (status?.eulaAccepted) document.getElementById('server-eula').checked = true;
}

export async function refreshServerStatus() {
  const id = getSelectedServerId();
  if (!id || !gameDir()) { setStatus(null); return; }
  try {
    setStatus(await invoke('server_status', { gameDir: gameDir(), serverId: id }));
  } catch (error) {
    setStatus(null);
    stateLabel.textContent = String(error);
  }
}

async function loadVersions() {
  const generation = ++selectionGeneration;
  const platform = getServerPlatform();
  const previous = versionSelect.value || localStorage.getItem(`server_version_${platform}`) || document.getElementById('version-select')?.value;
  versionSelect.replaceChildren();
  const pending = document.createElement('option');
  pending.textContent = 'Загрузка версий...';
  pending.value = '';
  versionSelect.appendChild(pending);
  let versions = [];
  if (platform === 'paper' || platform === 'purpur') {
    try {
      versions = await invoke('server_versions', { platform });
    } catch (error) {
      toast(`Не удалось загрузить версии ${platform}: ${error}`, 'warning');
    }
  }
  if (generation !== selectionGeneration) return;
  versionSelect.replaceChildren();
  // BuildTools distributions have no public binary catalog. Use the game version list for import.
  if (versions.length === 0) {
    versions = [...document.querySelectorAll('#version-select option')].map(option => option.value).filter(Boolean);
  }
  for (const version of [...new Set(versions)]) {
    if (!/^[A-Za-z0-9.]{1,40}$/.test(version)) continue;
    const option = document.createElement('option');
    option.value = version;
    option.textContent = version;
    versionSelect.appendChild(option);
  }
  if (versionSelect.options.length === 0) {
    const empty = document.createElement('option');
    empty.value = '';
    empty.textContent = 'Версии недоступны';
    versionSelect.appendChild(empty);
  }
  if (previous && [...versionSelect.options].some(option => option.value === previous)) versionSelect.value = previous;
  if (!versionSelect.value && versionSelect.options.length) versionSelect.selectedIndex = 0;
  document.getElementById('server-platform-note').textContent = ['spigot', 'craftbukkit'].includes(platform)
    ? 'Spigot и CraftBukkit нужно собрать через официальный BuildTools, затем выбрать полученный JAR. Bukkit — API, его отдельного серверного JAR нет.'
    : 'Скачивание из официального каталога. Используется стабильная сборка выбранной версии.';
  await refreshServerStatus();
  emitSelection();
}

export function initServerPanel() {
  if (!platformSelect || !versionSelect) return;
  const saved = localStorage.getItem('server_platform');
  if (['paper', 'purpur', 'spigot', 'craftbukkit'].includes(saved)) platformSelect.value = saved;
  platformSelect.addEventListener('change', () => {
    localStorage.setItem('server_platform', getServerPlatform());
    loadVersions();
  });
  versionSelect.addEventListener('change', async () => {
    localStorage.setItem(`server_version_${getServerPlatform()}`, getServerMinecraftVersion());
    await refreshServerStatus();
    emitSelection();
  });
  document.getElementById('game-dir-input')?.addEventListener('change', refreshServerStatus);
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
    stateLabel.textContent = 'Установка...';
    try {
      if (['spigot', 'craftbukkit'].includes(getServerPlatform())) {
        const imported = await invoke('server_import', { gameDir: gameDir(), serverId });
        if (imported) toast('Серверный JAR импортирован', 'success');
      } else {
        await invoke('server_install', { gameDir: gameDir(), serverId });
        toast('Сервер установлен', 'success');
      }
    } catch (error) { toast(`Установка сервера: ${error}`, 'error'); }
    finally { await refreshServerStatus(); }
  });
  startButton.addEventListener('click', async () => {
    const serverId = getSelectedServerId();
    if (!serverId) return;
    startButton.disabled = true;
    try {
      if (!currentStatus?.eulaAccepted) {
        if (!document.getElementById('server-eula').checked) throw new Error('Сначала прочитай и прими Minecraft EULA');
        await invoke('server_accept_eula', { gameDir: gameDir(), serverId });
      }
      await invoke('server_start', { gameDir: gameDir(), serverId, ramMb: Number(document.getElementById('server-ram').value) });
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
