import { setHTML, setText, t } from './i18n.js';
/**
 * versions.js — Version list fetching and UI
 */
import { toast } from './toast.js';
import { loaderChoices, validateLoaderCatalog } from './loader-catalog.js';
import { readSelectedLoader, saveSelectedLoader } from './version-selection.js';
const { invoke } = window.__TAURI__.core;

let versions = [];
let selectedVersion       = null;
let installedMap          = {}; // { [mcVersion]: { installed: bool, vanilla: bool, fabric: bool, forge: bool, neoforge: bool } }
let latestFabricLoader    = null; // auto-selected, not shown to user
let latestForgeVersion    = null; // auto-selected, not shown to user
let latestNeoForgeVersion = null; // auto-selected, not shown to user
let loaderRequestGeneration = 0;
let availableLoaders = {};
let requestedLoader = 'vanilla';
let manifestRequestGeneration = 0;

export function getSelectedVersion()         { return selectedVersion; }
export function getSelectedFabricLoader()    { return latestFabricLoader; }
export function getSelectedForgeVersion()    { return latestForgeVersion; }
export function getSelectedNeoForgeVersion() { return latestNeoForgeVersion; }
export function getSelectedForgeOptiFine()   { return availableLoaders[selectedVersion?.id]?.forgeoptifine || null; }
export function getInstalledMap()            { return installedMap; }
export function getVersionCatalog()          { return versions; }

// Points the launch bar at a version and loader, as picking them by hand would.
export function selectVersionAndLoader(id, loader) {
  saveSelectedLoader(localStorage, id, loader);
  if (!versionSelect.querySelector(`option[value="${CSS.escape(id)}"]`)) renderVersionOptions('');
  if (!versionSelect.querySelector(`option[value="${CSS.escape(id)}"]`)) return false;
  versionSelect.value = id;
  versionSelect.dispatchEvent(new Event('change'));
  return true;
}

export function isCurrentCombinationInstalled() {
  if (!selectedVersion) return false;
  const inst = installedMap[selectedVersion.id];
  if (!inst) return false;
  const loader = loaderSelect.value;
  if (loader === 'fabric') return !!inst.fabric;
  if (loader === 'forge') return !!inst.forge;
  if (loader === 'neoforge') return !!inst.neoforge;
  if (loader === 'optifine') return !!inst.optifine;
  if (loader === 'forgeoptifine') return !!inst.forgeoptifine;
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
    const gameDir = localStorage.getItem('game_dir') || await invoke('get_game_dir');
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

let currentVersionSearchQuery = '';

export function getVersionSearchQuery() {
  return currentVersionSearchQuery;
}

export function setVersionSearchQuery(q) {
  currentVersionSearchQuery = (q || '').trim();
  renderVersionOptions();
}

export function renderVersionOptions(filterQuery = null) {
  if (!versions || versions.length === 0) return;

  if (filterQuery !== null) {
    currentVersionSearchQuery = filterQuery.trim();
  }

  const showSnapshots = localStorage.getItem('show_snapshots') === 'true';
  const query = currentVersionSearchQuery.toLowerCase();
  const currentSelectedId = selectedVersion?.id || versionSelect.value || localStorage.getItem('selected_version');
  setHTML(versionSelect, '');

  const compareVersionsDesc = (a, b) => {
    if (a.releaseTime && b.releaseTime) {
      const diff = new Date(b.releaseTime).getTime() - new Date(a.releaseTime).getTime();
      if (!isNaN(diff) && diff !== 0) return diff;
    }
    return b.id.localeCompare(a.id, undefined, { numeric: true, sensitivity: 'base' });
  };

  const installedIds = Object.keys(installedMap).filter(id => installedMap[id]?.installed);
  const installedSet = new Set(installedIds);

  const appendGroupHeader = (title) => {
    const header = document.createElement('option');
    header.disabled = true;
    header.className = 'select-group-header';
    setText(header, `── ${title} ──`);
    versionSelect.appendChild(header);
  };

  const appendVersionOption = (v, isInstalled = false) => {
    const opt = document.createElement('option');
    opt.value = v.id;
    setText(opt, isInstalled ? `✓ ${v.id}` : v.id);
    opt.dataset.url = v.url || '';
    versionSelect.appendChild(opt);
  };

  // If search query is active
  if (query) {
    // 1. Matching downloaded versions
    const matchingInstalled = installedIds
      .filter(id => id.toLowerCase().includes(query))
      .map(id => {
        const found = versions.find(v => v.id === id);
        return found ? { ...found } : { id, type: 'release', url: '' };
      });
    matchingInstalled.sort(compareVersionsDesc);

    // 2. Matching releases (not installed)
    const matchingReleases = versions.filter(v => {
      if (installedSet.has(v.id)) return false;
      return v.type === 'release' && v.id.toLowerCase().includes(query);
    });
    matchingReleases.sort(compareVersionsDesc);

    // 3. Matching snapshots (not installed, only if showSnapshots is true)
    let matchingSnapshots = [];
    if (showSnapshots) {
      matchingSnapshots = versions.filter(v => {
        if (installedSet.has(v.id)) return false;
        return v.type !== 'release' && v.id.toLowerCase().includes(query);
      });
      matchingSnapshots.sort(compareVersionsDesc);
    }

    const totalMatches = matchingInstalled.length + matchingReleases.length + matchingSnapshots.length;

    if (totalMatches > 0) {
      if (matchingInstalled.length > 0) {
        appendGroupHeader(`Скачанные версии (${matchingInstalled.length})`);
        matchingInstalled.forEach(v => appendVersionOption(v, true));
      }

      if (matchingReleases.length > 0) {
        appendGroupHeader(`Релизы (${matchingReleases.length})`);
        matchingReleases.forEach(v => appendVersionOption(v, false));
      }

      if (matchingSnapshots.length > 0) {
        appendGroupHeader(`Снапшоты (${matchingSnapshots.length})`);
        matchingSnapshots.forEach(v => appendVersionOption(v, false));
      }

      const allMatches = [...matchingInstalled, ...matchingReleases, ...matchingSnapshots];
      if (currentSelectedId && allMatches.some(v => v.id === currentSelectedId)) {
        versionSelect.value = currentSelectedId;
      } else {
        versionSelect.value = allMatches[0].id;
      }
    } else {
      const emptyOpt = document.createElement('option');
      emptyOpt.disabled = true;
      setText(emptyOpt, 'Версии не найдены');
      versionSelect.appendChild(emptyOpt);
    }

    return;
  }

  // Normal view:
  // 1. Скачанные версии
  const installedList = installedIds.map(id => {
    const found = versions.find(v => v.id === id);
    return found ? { ...found } : { id, type: 'release', url: '' };
  });
  installedList.sort(compareVersionsDesc);

  if (installedList.length > 0) {
    appendGroupHeader('Скачанные версии');
    installedList.forEach(v => appendVersionOption(v, true));
  }

  // 2. Релизы (strictly release type, uninstalled)
  const releaseList = versions.filter(v => {
    if (installedSet.has(v.id)) return false;
    return v.type === 'release';
  });
  releaseList.sort(compareVersionsDesc);

  if (releaseList.length > 0) {
    appendGroupHeader('Релизы');
    releaseList.forEach(v => appendVersionOption(v, false));
  }

  // 3. Снапшоты (strictly non-release, uninstalled, only when showSnapshots is true)
  let snapshotList = [];
  if (showSnapshots) {
    snapshotList = versions.filter(v => {
      if (installedSet.has(v.id)) return false;
      return v.type !== 'release';
    });
    snapshotList.sort(compareVersionsDesc);

    if (snapshotList.length > 0) {
      appendGroupHeader('Снапшоты');
      snapshotList.forEach(v => appendVersionOption(v, false));
    }
  }

  // Restore selection
  if (currentSelectedId && (versions.find(v => v.id === currentSelectedId) || installedMap[currentSelectedId])) {
    versionSelect.value = currentSelectedId;
  } else if (installedList.length > 0) {
    versionSelect.value = installedList[0].id;
  } else if (releaseList.length > 0) {
    versionSelect.value = releaseList[0].id;
  } else if (snapshotList.length > 0) {
    versionSelect.value = snapshotList[0].id;
  }
}

export function updateLoaderOptions() {
  const mc = selectedVersion?.id || versionSelect.value;
  const inst = mc ? (installedMap[mc] || {}) : {};
  const catalog = availableLoaders[mc];
  const choices = loaderChoices(catalog, inst);
  // Keep the remembered type visible while its catalog is loading or offline.
  if (!catalog && !choices.some(choice => choice.id === requestedLoader)) {
    const label = { fabric: 'Fabric', forge: 'Forge', neoforge: 'NeoForge', optifine: 'OptiFine', forgeoptifine: 'ForgeOptiFine' }[requestedLoader];
    if (label) choices.push({ id: requestedLoader, label });
  }
  loaderSelect.replaceChildren();
  for (const choice of choices) {
    const option = document.createElement('option');
    option.value = choice.id;
    setText(option, choice.label);
    loaderSelect.appendChild(option);
  }
  loaderSelect.value = choices.some(x => x.id === requestedLoader) ? requestedLoader : 'vanilla';
  latestFabricLoader = catalog?.fabric?.version || null;
  latestForgeVersion = catalog?.forge?.version || null;
  latestNeoForgeVersion = catalog?.neoforge?.version || null;
}

export async function initVersions() {
  const request = ++manifestRequestGeneration;
  const catalogStatus = document.getElementById('version-catalog-status');
  if (catalogStatus) setText(catalogStatus, 'Обновление каталога версий...');
  if (!versions.length) setHTML(versionSelect, '<option value="">Загрузка...</option>');

  const gameDirInput = document.getElementById('game-dir-input');
  const gameDir = localStorage.getItem('game_dir') || await invoke('get_game_dir');
  if (gameDir) {
    try {
      const res = await invoke('get_installed_versions', { gameDir });
      if (request !== manifestRequestGeneration) return;
      installedMap = (typeof res === 'object' && res !== null) ? res : {};
    } catch (e) {
      console.warn('Could not check installed versions:', e);
    }
  }

  try {
    const manifest = await invoke('fetch_version_manifest');
    if (request !== manifestRequestGeneration) return;
    if (!Array.isArray(manifest.versions) || !manifest.versions.length) throw Error('Version catalog is empty');
    versions = manifest.versions;
    if (catalogStatus) setText(catalogStatus, manifest._catalog_source === 'cache'
      ? 'Сеть недоступна: показан сохранённый каталог. Для загрузки выбери доступное зеркало.'
      : manifest._catalog_source === 'bundled'
        ? 'Сеть недоступна: показан каталог из сборки. Для загрузки выбери доступное зеркало.'
        : 'Каталог версий обновлён.');

    renderVersionOptions();

    // Select saved or latest release
    const savedVersion = localStorage.getItem('selected_version');
    if (savedVersion && (versions.find(v => v.id === savedVersion) || installedMap[savedVersion])) {
      versionSelect.value = savedVersion;
    }

    onVersionChange();

  } catch (err) {
    if (request !== manifestRequestGeneration) return;
    console.warn('Network manifest fetch failed, falling back to offline installed versions:', err);
    // Keep the full catalog and its download URLs when a refresh fails.
    if (versions.some(v => v.url)) {
      renderVersionOptions();
      onVersionChange();
      if (catalogStatus) setText(catalogStatus, 'Не удалось обновить каталог. Сохранён предыдущий список версий.');
      return;
    }
    if (catalogStatus) setText(catalogStatus, 'Каталог недоступен. Выбери другое зеркало и обнови список версий.');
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
      setHTML(versionSelect, '<option value="">Нет сети и установленных версий</option>');
      toast(`Не удалось загрузить версии: ${err}`, 'error');
    }
  }
}

versionSelect.addEventListener('change', onVersionChange);

// ── Badge and Status ──────────────────────────────────────────
export function updateVersionBadge() {
  // Builds and the home screen follow the launch bar's version and loader.
  window.dispatchEvent(new CustomEvent('launch-target-changed'));
  const id = selectedVersion?.id;
  if (!id) {
    setText(versionBadge, '—');
    versionBadge.className = 'version-badge';
    if (installStatus) installStatus.className = 'install-status hidden';
    return;
  }

  const loader = loaderSelect.value;
  versionBadge.className = 'version-badge'; // reset

  if (loader === 'fabric') {
    setText(versionBadge, `${id} Fabric`);
    versionBadge.classList.add('is-fabric');
  } else if (loader === 'forge') {
    setText(versionBadge, `${id} Forge`);
    versionBadge.classList.add('is-forge');
  } else if (loader === 'neoforge') {
    setText(versionBadge, `${id} NeoForge`);
    versionBadge.classList.add('is-neoforge');
  } else if (loader === 'optifine') {
    setText(versionBadge, `${id} OptiFine`);
    versionBadge.classList.add('is-optifine');
  } else if (loader === 'forgeoptifine') {
    setText(versionBadge, `${id} ForgeOptiFine`);
    versionBadge.classList.add('is-forge');
  } else {
    setText(versionBadge, id);
    versionBadge.classList.add('is-vanilla');
  }

  // Update status badge & play button text
  const isInstalled = isCurrentCombinationInstalled();
  if (installStatus) {
    installStatus.classList.remove('hidden');
    if (isInstalled) {
      installStatus.className = 'install-status is-installed';
      setText(installStatus, 'Установлено');
    } else {
      installStatus.className = 'install-status not-installed';
      setText(installStatus, 'Не установлено');
    }
  }

  const playLabel = document.getElementById('play-label');
  const btnPlay = document.getElementById('btn-play');
  if (playLabel && (!btnPlay || !btnPlay.disabled || playLabel.textContent === t('ИГРАТЬ') || playLabel.textContent === t('СКАЧАТЬ И ИГРАТЬ'))) {
    if (!btnPlay || !btnPlay.classList.contains('is-running')) {
      setText(playLabel, isInstalled ? 'ИГРАТЬ' : 'СКАЧАТЬ И ИГРАТЬ');
    }
  }
}

function onVersionChange() {
  const id  = versionSelect.value;
  const opt = versionSelect.querySelector(`option[value="${id}"]`);
  if (!id || !opt) { selectedVersion = null; updateVersionBadge(); return; }

  selectedVersion = { id, url: opt.dataset.url };
  localStorage.setItem('selected_version', id);
  requestedLoader = readSelectedLoader(localStorage, id);

  updateLoaderOptions();

  const requestId = ++loaderRequestGeneration;
  updateVersionBadge();
  loadAvailableLoaders(id, requestId);
}

// ── Loader type ───────────────────────────────────────────────
loaderSelect.addEventListener('change', () => {
  requestedLoader = loaderSelect.value;
  saveSelectedLoader(localStorage, selectedVersion?.id, requestedLoader);
  updateLoaderOptions();
  updateVersionBadge();
});

async function loadAvailableLoaders(mcVersion, requestId) {
  try {
    const value = await invoke('fetch_loader_availability', { mcVersion });
    if (requestId !== loaderRequestGeneration || versionSelect.value !== mcVersion) return;
    availableLoaders[mcVersion] = validateLoaderCatalog(value, mcVersion);
    updateLoaderOptions();
    updateVersionBadge();
  } catch (err) {
    if (requestId !== loaderRequestGeneration || versionSelect.value !== mcVersion) return;
    console.warn('Loader availability is unavailable; installed variants remain usable:', err);
    updateLoaderOptions();
    updateVersionBadge();
  }
}
