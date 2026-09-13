/**
 * versions.js — Version list fetching and UI
 */
import { toast } from './toast.js';
const { invoke } = window.__TAURI__.core;

let versions = [];
let selectedVersion       = null;
let installedMap          = {}; // { [mcVersion]: { installed: bool, vanilla: bool, fabric: bool, forge: bool, neoforge: bool } }
let latestFabricLoader    = null; // auto-selected, not shown to user
let latestForgeVersion    = null; // auto-selected, not shown to user
let latestNeoForgeVersion = null; // auto-selected, not shown to user

export function getSelectedVersion()         { return selectedVersion; }
export function getSelectedFabricLoader()    { return latestFabricLoader; }
export function getSelectedForgeVersion()    { return latestForgeVersion; }
export function getSelectedNeoForgeVersion() { return latestNeoForgeVersion; }
export function getInstalledMap()            { return installedMap; }

export function isCurrentCombinationInstalled() {
  if (!selectedVersion) return false;
  const inst = installedMap[selectedVersion.id];
  if (!inst) return false;
  const loader = loaderSelect.value;
  if (loader === 'fabric') return !!inst.fabric;
  if (loader === 'forge') return !!inst.forge;
  if (loader === 'neoforge') return !!inst.neoforge;
  return !!inst.vanilla;
}

const versionSelect      = document.getElementById('version-select');
const loaderSelect       = document.getElementById('loader-select');
const fabricLoaderSelect = document.getElementById('fabric-loader-select'); // hidden element
const versionBadge       = document.getElementById('version-badge');
const installStatus      = document.getElementById('install-status');

export async function refreshInstalledVersions() {
  try {
    const gameDirInput = document.getElementById('game-dir-input');
    const gameDir = gameDirInput?.value?.trim() || localStorage.getItem('game_dir') || await invoke('get_game_dir');
    if (!gameDir) return;

    const res = await invoke('get_installed_versions', { gameDir });
    installedMap = (typeof res === 'object' && res !== null) ? res : {};

    renderVersionOptions();
    updateLoaderOptions();
    updateVersionBadge();
  } catch (err) {
    console.error('Failed to refresh installed versions:', err);
  }
}

export function renderVersionOptions() {
  if (!versions || versions.length === 0) return;

  const showSnapshots = localStorage.getItem('show_snapshots') === 'true';
  const currentSelectedId = selectedVersion?.id || versionSelect.value || localStorage.getItem('selected_version');
  versionSelect.innerHTML = '';

  const compareVersionsDesc = (a, b) => {
    if (a.releaseTime && b.releaseTime) {
      const diff = new Date(b.releaseTime).getTime() - new Date(a.releaseTime).getTime();
      if (!isNaN(diff) && diff !== 0) return diff;
    }
    return b.id.localeCompare(a.id, undefined, { numeric: true, sensitivity: 'base' });
  };

  // 1. Installed versions group (if any)
  const installedIds = Object.keys(installedMap).filter(id => installedMap[id]?.installed);
  const installedSet = new Set(installedIds);
  const installedList = installedIds.map(id => {
    const found = versions.find(v => v.id === id);
    return found ? { ...found } : { id, type: 'release', url: '' };
  });
  installedList.sort(compareVersionsDesc);

  if (installedList.length > 0) {
    const header = document.createElement('option');
    header.disabled = true;
    header.className = 'select-group-header';
    header.textContent = '── Скачанные версии ──';
    versionSelect.appendChild(header);

    installedList.forEach(v => {
      const opt = document.createElement('option');
      opt.value = v.id;
      opt.textContent = `✓ ${v.id}`;
      opt.dataset.url = v.url || '';
      versionSelect.appendChild(opt);
    });
  }

  // 2. Releases group (only versions not already listed in installed group)
  const releases = versions.filter(v => v.type === 'release' && !installedSet.has(v.id));
  releases.sort(compareVersionsDesc);
  if (releases.length > 0) {
    const header = document.createElement('option');
    header.disabled = true;
    header.className = 'select-group-header';
    header.textContent = '── Релизы ──';
    versionSelect.appendChild(header);

    releases.forEach(v => {
      const opt = document.createElement('option');
      opt.value = v.id;
      opt.textContent = v.id;
      opt.dataset.url = v.url || '';
      versionSelect.appendChild(opt);
    });
  }

  // 3. Snapshots group (only if showSnapshots is enabled and not in installed group)
  if (showSnapshots) {
    const snapshots = versions.filter(v => v.type === 'snapshot' && !installedSet.has(v.id));
    snapshots.sort(compareVersionsDesc);
    if (snapshots.length > 0) {
      const header = document.createElement('option');
      header.disabled = true;
      header.className = 'select-group-header';
      header.textContent = '── Снапшоты ──';
      versionSelect.appendChild(header);

      snapshots.forEach(v => {
        const opt = document.createElement('option');
        opt.value = v.id;
        opt.textContent = v.id;
        opt.dataset.url = v.url || '';
        versionSelect.appendChild(opt);
      });
    }
  }

  // Restore selection
  if (currentSelectedId && (versions.find(v => v.id === currentSelectedId) || installedMap[currentSelectedId])) {
    versionSelect.value = currentSelectedId;
  } else if (installedList.length > 0) {
    versionSelect.value = installedList[0].id;
  } else if (releases.length > 0) {
    versionSelect.value = releases[0].id;
  }
}

export function updateLoaderOptions() {
  const mc = selectedVersion?.id || versionSelect.value;
  const inst = mc ? (installedMap[mc] || {}) : {};

  const optVanilla  = loaderSelect.querySelector('option[value="vanilla"]');
  const optFabric   = loaderSelect.querySelector('option[value="fabric"]');
  const optForge    = loaderSelect.querySelector('option[value="forge"]');
  const optNeoForge = loaderSelect.querySelector('option[value="neoforge"]');

  if (optVanilla) {
    optVanilla.textContent = inst.vanilla ? 'Vanilla  ✓' : 'Vanilla';
  }
  if (optFabric) {
    optFabric.textContent = inst.fabric ? 'Fabric  ✓' : 'Fabric';
  }
  if (optForge) {
    optForge.textContent = inst.forge ? 'Forge  ✓' : 'Forge';
  }
  if (optNeoForge) {
    optNeoForge.textContent = inst.neoforge ? 'NeoForge  ✓' : 'NeoForge';
  }
}

export async function initVersions() {
  versionSelect.innerHTML = '<option value="">Загрузка...</option>';

  const gameDirInput = document.getElementById('game-dir-input');
  const gameDir = gameDirInput?.value?.trim() || localStorage.getItem('game_dir') || await invoke('get_game_dir');
  if (gameDir) {
    try {
      const res = await invoke('get_installed_versions', { gameDir });
      installedMap = (typeof res === 'object' && res !== null) ? res : {};
    } catch (e) {
      console.warn('Could not check installed versions:', e);
    }
  }

  try {
    const manifest = await invoke('fetch_version_manifest');
    versions = manifest.versions || [];

    renderVersionOptions();

    // Select saved or latest release
    const savedVersion = localStorage.getItem('selected_version');
    if (savedVersion && (versions.find(v => v.id === savedVersion) || installedMap[savedVersion])) {
      versionSelect.value = savedVersion;
    }

    onVersionChange();

  } catch (err) {
    console.warn('Network manifest fetch failed, falling back to offline installed versions:', err);
    const installedIds = Object.keys(installedMap).filter(id => installedMap[id]?.installed);
    if (installedIds.length > 0) {
      versions = installedIds.map(id => ({ id, type: 'release', url: '' }));
      renderVersionOptions();
      const savedVersion = localStorage.getItem('selected_version');
      if (savedVersion && installedMap[savedVersion]) {
        versionSelect.value = savedVersion;
      }
      onVersionChange();
      toast('Оффлайн режим: загружены установленные версии', 'info');
    } else {
      versionSelect.innerHTML = '<option value="">Нет сети и установленных версий</option>';
      toast(`Не удалось загрузить версии: ${err}`, 'error');
    }
  }
}

versionSelect.addEventListener('change', onVersionChange);

// ── Badge and Status ──────────────────────────────────────────
export function updateVersionBadge() {
  const id = selectedVersion?.id;
  if (!id) {
    versionBadge.textContent = '—';
    versionBadge.className = 'version-badge';
    if (installStatus) installStatus.className = 'install-status hidden';
    return;
  }

  const loader = loaderSelect.value;
  versionBadge.className = 'version-badge'; // reset

  if (loader === 'fabric') {
    versionBadge.textContent = `${id} · Fabric`;
    versionBadge.classList.add('is-fabric');
  } else if (loader === 'forge') {
    versionBadge.textContent = `${id} · Forge`;
    versionBadge.classList.add('is-forge');
  } else if (loader === 'neoforge') {
    versionBadge.textContent = `${id} · NeoForge`;
    versionBadge.classList.add('is-neoforge');
  } else {
    versionBadge.textContent = id;
    versionBadge.classList.add('is-vanilla');
  }

  // Update status badge & play button text
  const isInstalled = isCurrentCombinationInstalled();
  if (installStatus) {
    installStatus.classList.remove('hidden');
    if (isInstalled) {
      installStatus.className = 'install-status is-installed';
      installStatus.textContent = '● Установлено';
    } else {
      installStatus.className = 'install-status not-installed';
      installStatus.textContent = '○ Не установлено';
    }
  }

  const playLabel = document.getElementById('play-label');
  const btnPlay = document.getElementById('btn-play');
  if (playLabel && (!btnPlay || !btnPlay.disabled || playLabel.textContent === 'ИГРАТЬ' || playLabel.textContent === 'СКАЧАТЬ И ИГРАТЬ')) {
    if (!btnPlay || !btnPlay.classList.contains('is-running')) {
      playLabel.textContent = isInstalled ? 'ИГРАТЬ' : 'СКАЧАТЬ И ИГРАТЬ';
    }
  }
}

function onVersionChange() {
  const id  = versionSelect.value;
  const opt = versionSelect.querySelector(`option[value="${id}"]`);
  if (!id || !opt) { selectedVersion = null; updateVersionBadge(); return; }

  selectedVersion = { id, url: opt.dataset.url };
  localStorage.setItem('selected_version', id);

  updateLoaderOptions();

  // Load loader-specific versions if needed
  if (loaderSelect.value === 'fabric')        loadFabricVersions(id);
  else if (loaderSelect.value === 'forge')    loadForgeVersions(id);
  else if (loaderSelect.value === 'neoforge') loadNeoForgeVersions(id);
  else updateVersionBadge(); // vanilla — обновляем сразу
}

// ── Loader type ───────────────────────────────────────────────
loaderSelect.addEventListener('change', () => {
  const val = loaderSelect.value;

  // Сбрасываем лоадеры при каждой смене
  latestFabricLoader    = null;
  latestForgeVersion    = null;
  latestNeoForgeVersion = null;

  updateLoaderOptions();
  updateVersionBadge();

  if (val === 'fabric' && versionSelect.value) {
    loadFabricVersions(versionSelect.value);   // обновит плашку после загрузки
  } else if (val === 'forge' && versionSelect.value) {
    loadForgeVersions(versionSelect.value);    // обновит плашку после загрузки
  } else if (val === 'neoforge' && versionSelect.value) {
    loadNeoForgeVersions(versionSelect.value);
  }
});

async function loadFabricVersions(mcVersion) {
  latestFabricLoader = null;
  try {
    const loaders = await invoke('fetch_fabric_versions', { mcVersion });
    if (!Array.isArray(loaders) || loaders.length === 0) {
      toast(`⚠️ Fabric недоступен для MC ${mcVersion}. Сброшено на Vanilla.`, 'warning');
      loaderSelect.value = 'vanilla';
      updateLoaderOptions();
      updateVersionBadge();
      return;
    }
    const ver = loaders[0]?.loader?.version || loaders[0]?.version || null;
    latestFabricLoader = ver;
    if (fabricLoaderSelect) fabricLoaderSelect.innerHTML = ver
      ? `<option value="${ver}">${ver}</option>`
      : '';
  } catch (_) {
    latestFabricLoader = null;
    const isInstalled = installedMap[mcVersion]?.fabric;
    if (isInstalled) {
      toast(`Оффлайн: используется установленный Fabric`, 'info');
    } else {
      toast(`⚠️ Не удалось загрузить версии Fabric`, 'error');
      loaderSelect.value = 'vanilla';
      updateLoaderOptions();
    }
  } finally {
    updateVersionBadge();
  }
}

async function loadForgeVersions(mcVersion) {
  latestForgeVersion = null;
  try {
    const versions = await invoke('fetch_forge_versions', { mcVersion });
    if (!Array.isArray(versions) || versions.length === 0) {
      toast(`⚠️ Forge недоступен для MC ${mcVersion}. Сброшено на Vanilla.`, 'warning');
      loaderSelect.value = 'vanilla';
      updateLoaderOptions();
      updateVersionBadge();
      return;
    }
    latestForgeVersion = versions[0]; // First = latest
  } catch (_) {
    latestForgeVersion = null;
    const isInstalled = installedMap[mcVersion]?.forge;
    if (isInstalled) {
      toast(`Оффлайн: используется установленный Forge`, 'info');
    } else {
      toast(`⚠️ Не удалось загрузить версии Forge`, 'error');
      loaderSelect.value = 'vanilla';
      updateLoaderOptions();
    }
  } finally {
    updateVersionBadge();
  }
}

async function loadNeoForgeVersions(mcVersion) {
  latestNeoForgeVersion = null;
  try {
    const versions = await invoke('fetch_neoforge_versions', { mcVersion });
    if (Array.isArray(versions) && versions.length > 0) {
      latestNeoForgeVersion = versions[0];
    } else {
      toast(`⚠️ NeoForge недоступен для MC ${mcVersion}. Сброшено на Vanilla.`, 'warning');
      loaderSelect.value = 'vanilla';
      updateLoaderOptions();
      updateVersionBadge();
      return;
    }
  } catch (_) {
    latestNeoForgeVersion = null;
    const isInstalled = installedMap[mcVersion]?.neoforge;
    if (isInstalled) {
      toast(`Оффлайн: используется установленный NeoForge`, 'info');
    } else {
      toast(`⚠️ Не удалось загрузить версии NeoForge`, 'error');
      loaderSelect.value = 'vanilla';
      updateLoaderOptions();
    }
  } finally {
    updateVersionBadge();
  }
}
