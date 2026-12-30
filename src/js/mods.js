import { setText, setAttr, setHTML, getLanguage } from './i18n.js';
/**
 * ChillLauncher — Content Management System (v1.0.0)
 * Integrates Modrinth API v2 for Mods, Shaders, Resourcepacks, Maps, and Modpacks.
 */

import { toast } from './toast.js';
import { showConfirm } from './confirm.js';
import { getSelectedVersion } from './versions.js';
import { getActiveBuild, buildModsKey } from './builds.js';
import { initServerPanel, getSelectedServerId, getServerMinecraftVersion, getServerPlatform, isServerInstalled } from './servers.js';
import { riseIn } from './motion.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

let currentCategory = 'mods'; // 'mods' | 'shaders' | 'resourcepacks' | 'maps' | 'modpacks'
let currentTab = 'catalog';    // 'catalog' | 'installed'
let currentProvider = localStorage.getItem('content_provider') === 'curseforge' ? 'curseforge' : 'modrinth';
function providerName() { return currentProvider === 'curseforge' ? 'CurseForge' : 'Modrinth'; }
let searchDebounceTimer = null;
let installedContentCache = [];
let catalogRequestGeneration = 0;
let installedRefreshGeneration = 0;
let contentCountGeneration = 0;
let contentProgressListenerReady = false;
const activeContentInstalls = new Map();
const activeContentInstallByProject = new Map();
const pluginLoaders = {
  paper: ['paper', 'spigot', 'bukkit'],
  purpur: ['purpur', 'paper', 'spigot', 'bukkit'],
  spigot: ['spigot', 'bukkit'],
  craftbukkit: ['bukkit'],
};
// Search and provider are deliberately excluded so one batch can span both catalogs.
function contentTarget() {
  const plugins = currentCategory === 'plugins';
  return {
    category: currentCategory,
    gameDir: getGameDir(),
    subfolder: getActiveSubfolder(),
    loader: plugins ? getServerPlatform() : getActiveLoader(),
    version: plugins ? getServerMinecraftVersion() : getSelectedVersion()?.id,
  };
}

const selectedContent = new Map();
let selectionTarget = '';
let installingBatch = false;

function updateContentBatch() {
  const target = JSON.stringify(contentTarget());
  if (selectionTarget !== target) {
    selectedContent.clear();
    selectionTarget = target;
  }
  const bar = document.getElementById('content-batch');
  const install = document.getElementById('content-install-selected');
  bar.classList.toggle('hidden', !selectedContent.size);
  setText(install, installingBatch ? 'Установка...' : `Установить (${selectedContent.size})`);
  install.title = Array.from(selectedContent.values(), p => p.title).join(', ');
  install.disabled = installingBatch || activeContentInstalls.size > 0;
  document.getElementById('content-clear-selected').disabled = installingBatch;
  document.querySelectorAll('#mods-catalog-grid .content-pick').forEach(box => {
    const button = box.closest('.content-actions').querySelector('.btn-install-mod');
    box.checked = selectedContent.has(box.dataset.projectId);
    box.disabled = installingBatch || activeContentInstallByProject.has(button.dataset.operationKey);
    button.disabled = box.disabled;
  });
}

function contentOperationKey(target, projectId) {
  return JSON.stringify([target, projectId]);
}

function progressRatio(payload) {
  const downloaded = Number(payload.downloadedBytes || 0);
  const total = Number(payload.totalBytes || 0);
  return total > 0 ? Math.max(0, Math.min(1, downloaded / total)) : 0;
}

function progressPercent(payload, previous = 0) {
  const ratio = progressRatio(payload);
  switch (payload.phase) {
    case 'prepare': return Math.max(previous, 2);
    case 'download': {
      const span = payload.category === 'modpacks' ? 25 : 70;
      return Math.max(previous, Math.round(5 + ratio * span));
    }
    case 'extract': return Math.max(previous, payload.category === 'modpacks' ? 30 : 80);
    case 'files': {
      const done = Number(payload.filesDone || 0);
      const count = Math.max(1, Number(payload.filesTotal || 1));
      return Math.max(previous, Math.round(30 + ((done + ratio) / count) * 55));
    }
    case 'install': return Math.max(previous, 92);
    case 'done': return 100;
    default: return previous;
  }
}

function progressLabel(payload, percent) {
  if (payload.phase === 'prepare') return payload.message || 'Подготовка...';
  if (payload.phase === 'download') {
    const ratio = progressRatio(payload);
    return ratio > 0 ? `Скачивание ${Math.round(ratio * 100)}%` : 'Скачивание...';
  }
  if (payload.phase === 'files') {
    const done = Number(payload.filesDone || 0);
    const count = Number(payload.filesTotal || 0);
    return count > 0 ? `Файлы ${Math.min(done + 1, count)}/${count}` : 'Файлы модпака...';
  }
  if (payload.phase === 'extract') return payload.message || 'Распаковка...';
  if (payload.phase === 'install') return payload.message || 'Установка...';
  if (payload.phase === 'done' || percent >= 100) return 'Установлен';
  return payload.message || 'Установка...';
}

function applyInstallState(button, operation) {
  if (!button || !operation) return;
  button.disabled = true;
  button.setAttribute('aria-busy', 'true');
  button.classList.add('installing');
  button.style.setProperty('--install-progress', `${operation.percent || 0}%`);
  setText(button, operation.label || 'Подготовка...');
  setAttr(button, 'title', operation.currentFile
    ? `${operation.message || operation.label}: ${operation.currentFile}`
    : (operation.message || operation.label || 'Установка'));
}

function updateOperationButtons(operation) {
  document.querySelectorAll('.btn-install-mod[data-project-id]').forEach(button => {
    if (button.dataset.operationKey === operation.key) {
      applyInstallState(button, operation);
    }
  });
}

const checkedMissingMeta = new Set();
const metaEnrichInFlight = new Set();

function uiLocale() {
  const lang = getLanguage();
  return lang === 'en' ? 'en-US' : lang === 'sr' ? 'sr-Latn-RS' : lang === 'sr-cyrl' ? 'sr-Cyrl-RS' : 'ru-RU';
}

function resetOperationButtons(operation) {
  document.querySelectorAll('.btn-install-mod[data-project-id]').forEach(button => {
    if (button.dataset.operationKey === operation.key) {
      button.disabled = false;
      button.removeAttribute('aria-busy');
      button.classList.remove('installing', 'is-installed');
      button.style.removeProperty('--install-progress');
      setText(button, 'Установить');
      setAttr(button, 'title', '');
    }
  });
}

function setInstalledButtonLabels(button) {
  const installedSpan = document.createElement('span');
  installedSpan.className = 'btn-label-installed';
  setText(installedSpan, '✓ Установлен');
  const removeSpan = document.createElement('span');
  removeSpan.className = 'btn-label-remove';
  setText(removeSpan, '✕ Удалить');
  button.replaceChildren(installedSpan, removeSpan);
  setAttr(button, 'title', 'Нажми, чтобы удалить');
}

function sourceLabel(source) {
  if (source === 'modrinth') return 'Modrinth';
  if (source === 'curseforge') return 'CurseForge';
  return 'Локально';
}

function safeIconUrl(raw) {
  if (typeof raw !== 'string' || !raw.startsWith('https://')) return 'assets/logo.png';
  try {
    const parsed = new URL(raw);
    const h = parsed.hostname;
    if (h === 'cdn.modrinth.com' || h.endsWith('.modrinth.com') || h === 'media.forgecdn.net' || h.endsWith('.forgecdn.net')) {
      return parsed.href;
    }
  } catch { /* fall back to launcher icon */ }
  return 'assets/logo.png';
}

function buildMetaPayload(project) {
  const source = project.source === 'curseforge' ? 'curseforge' : 'modrinth';
  const rawIcon = typeof project.icon_url === 'string' && project.icon_url.startsWith('https://') ? project.icon_url : null;
  const rawDownloads = Number(project.downloads);
  return {
    source,
    projectId: project.project_id ? String(project.project_id) : null,
    slug: project.slug ? String(project.slug) : null,
    title: project.title ? String(project.title) : null,
    author: project.author ? String(project.author) : null,
    description: project.description ? String(project.description) : null,
    iconUrl: rawIcon,
    downloads: Number.isFinite(rawDownloads) && rawDownloads >= 0 ? Math.round(rawDownloads) : null,
    category: project.categories?.[0] ? String(project.categories[0]) : null,
    website: typeof project.website === 'string' && project.website.startsWith('https://') ? project.website : null,
  };
}

function handleContentInstallProgress(payload) {
  if (!payload?.operationId) return;
  const operation = activeContentInstalls.get(payload.operationId);
  if (!operation) return;
  operation.percent = progressPercent(payload, operation.percent);
  operation.label = progressLabel(payload, operation.percent);
  operation.message = payload.message || operation.label;
  operation.currentFile = payload.currentFile || '';
  updateOperationButtons(operation);
}

function isModdedCategory(category = currentCategory) {
  return category === 'mods' || category === 'modpacks';
}

function isSupportedModLoader(loader = getActiveLoader()) {
  return ['fabric', 'forge', 'neoforge'].includes(loader);
}

function unsupportedModLoaderMessage(category = currentCategory) {
  const type = getActiveLoader() === 'optifine' ? 'OptiFine' : 'Vanilla';
  const content = category === 'modpacks' ? 'Модпаки' : 'Моды';
  return `${content} нельзя установить для ${type}. Выберите Fabric, Forge или NeoForge в поле «Тип» внизу.`;
}

// The context line is a few words separated by spaces; each word is translated on its own.
function setContextWords(badge, words) {
  badge.replaceChildren(...words.flatMap((word, index) => {
    const span = document.createElement('span');
    setText(span, word);
    return index ? [' ', span] : [span];
  }));
}

function updateCatalogInfoBadge() {
  const badge = document.getElementById('mods-catalog-info');
  if (!badge) return;
  if (currentCategory === 'plugins') {
    setContextWords(badge, ['Плагины', getServerPlatform(), getServerMinecraftVersion() || '—']);
    return;
  }
  const ver = getSelectedVersion();
  const verText = ver ? ver.id : 'Все версии';
  if (isModdedCategory()) {
    const activeLoader = getActiveLoader();
    const loaderText = {
      fabric: 'Fabric', forge: 'Forge', neoforge: 'NeoForge', optifine: 'OptiFine', vanilla: 'Vanilla',
    }[activeLoader] || activeLoader;
    const catName = currentCategory === 'modpacks' ? 'Модпаки' : 'Моды';
    setContextWords(badge, [catName, verText, loaderText]);
  } else if (currentCategory === 'shaders') {
    setContextWords(badge, ['Шейдеры', verText, '(OptiFine / Iris)']);
  } else if (currentCategory === 'resourcepacks') {
    setContextWords(badge, ['Текстуры', verText]);
  } else if (currentCategory === 'maps') {
    setText(badge, 'Карты и сохранения миров');
  }
}

function escHtml(str) {
  if (typeof str !== 'string') return '';
  return str
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function formatBytes(bytes) {
  if (!bytes || bytes <= 0) return '0 КБ';
  const k = 1024;
  const sizes = ['Б', 'КБ', 'МБ', 'ГБ'];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return parseFloat((bytes / Math.pow(k, i)).toFixed(1)) + ' ' + sizes[i];
}

function getGameDir() {
  return localStorage.getItem('game_dir') || '';
}

export function isModIsolationEnabled() {
  return localStorage.getItem('isolate_mods') !== 'false';
}

export function getModsSubfolder() {
  if (!isModIsolationEnabled()) return null;
  const build = getActiveBuild();
  if (build) return buildModsKey(build);
  const ver = getSelectedVersion();
  return ver ? ver.id : null;
}

export function getActiveSubfolder() {
  if (currentCategory === 'plugins') return getSelectedServerId();
  if (currentCategory !== 'mods') return null;
  return getModsSubfolder();
}

export function getActiveLoader() {
  const select = document.getElementById('loader-select');
  const loader = select ? select.value : 'vanilla';
  return loader === 'forgeoptifine' ? 'forge' : loader;
}

function triggerTabAnimation(el) {
  if (!el) return;
  el.classList.remove('tab-fade-slide');
  void el.offsetWidth; // force browser reflow
  el.classList.add('tab-fade-slide');
}

function getCategoryMeta(category = currentCategory) {
  switch (category) {
    case 'plugins':
      return {
        type: 'plugin',
        label: 'Плагин',
        labelPlural: 'Плагины',
        folderName: 'Папка Plugins',
        iconClass: 'content-mods',
        placeholder: 'Поиск плагинов на Modrinth (EssentialsX, LuckPerms, WorldEdit)...',
        emptyCatalog: 'Для этой версии сервера плагины не найдены.',
        emptyInstalled: 'Папка plugins пуста. Выбери плагин в каталоге или добавь JAR вручную.',
      };
    case 'shaders':
      return {
        type: 'shader',
        label: 'Шейдер',
        labelPlural: 'Шейдеры',
        folderName: 'Папка Shaders',
        iconClass: 'content-shaders',
        placeholder: 'Поиск шейдеров на Modrinth (Complementary, BSL, Bliss, AstraLex)...',
        emptyCatalog: 'Шейдеры не найдены. Попробуйте изменить поисковый запрос.',
        emptyInstalled: 'Папка шейдеров пуста. Выберите шейдеры в каталоге Modrinth или скопируйте файлы в shaderpacks!',
      };
    case 'resourcepacks':
      return {
        type: 'resourcepack',
        label: 'Текстур-пак',
        labelPlural: 'Текстур-паки',
        folderName: 'Папка Resourcepacks',
        iconClass: 'content-resourcepacks',
        placeholder: 'Поиск текстур-паков на Modrinth (Bare Bones, Faithful, Fresh Animations)...',
        emptyCatalog: 'Текстур-паки не найдены. Попробуйте изменить поисковый запрос.',
        emptyInstalled: 'Папка текстур-паков пуста. Выберите текстуры в каталоге Modrinth или скопируйте файлы в resourcepacks!',
      };
    case 'maps':
      return {
        type: 'modpack',
        label: 'Карта',
        labelPlural: 'Карты',
        folderName: 'Папка Saves',
        iconClass: 'content-maps',
        placeholder: 'Поиск карт и миров на Modrinth (Parkour, Adventure, Survival, Escape, FNAF)...',
        emptyCatalog: 'Карты не найдены. Попробуйте изменить поисковый запрос.',
        emptyInstalled: 'Папка миров (saves) пуста. Установите карты из каталога Modrinth или добавьте папки в saves!',
      };
    case 'modpacks':
      return {
        type: 'modpack',
        label: 'Модпак',
        labelPlural: 'Модпаки',
        folderName: 'Папка Modpacks',
        iconClass: 'content-modpacks',
        placeholder: 'Поиск модпаков на Modrinth (Fabulously Optimized, Cobblemon, Better MC)...',
        emptyCatalog: 'Модпаки не найдены. Попробуйте изменить поисковый запрос.',
        emptyInstalled: 'Папка модпаков пуста. Установите готовую сборку из каталога Modrinth или поместите файл .mrpack в папку modpacks!',
      };
    default:
      return {
        type: 'mod',
        label: 'Мод',
        labelPlural: 'Моды',
        folderName: 'Папка Mods',
        iconClass: 'content-mods',
        placeholder: 'Поиск модов на Modrinth (Sodium, Iris, JEI, JourneyMap)...',
        emptyCatalog: 'Моды не найдены. Попробуйте изменить поисковый запрос или фильтры.',
        emptyInstalled: 'Папка модов пуста. Перейдите во вкладку «Каталог Modrinth» для установки или скопируйте файлы .jar вручную!',
      };
  }
}

// ── Modrinth API ─────────────────────────────────────────────

async function searchModrinth(query = '') {
  const category = currentCategory;
  const ver = getSelectedVersion();
  const mcVersion = category === 'plugins' ? getServerMinecraftVersion() : (ver ? ver.id : null);
  const loader = getActiveLoader();
  const meta = getCategoryMeta();

  const facets = [[`project_type:${meta.type}`]];
  if (mcVersion && category !== 'maps') {
    facets.push([`versions:${mcVersion}`]);
  }
  if (isModdedCategory(category) && isSupportedModLoader(loader)) {
    facets.push([`categories:${loader}`]);
  }
  if (category === 'plugins') {
    const loaders = pluginLoaders[getServerPlatform()];
    if (!loaders) return [];
    facets.push(loaders.map(name => `categories:${name}`));
  }

  let searchQuery = query.trim();
  if (category === 'maps' && !searchQuery) {
    searchQuery = 'map';
  }

  const facetsEncoded = encodeURIComponent(JSON.stringify(facets));
  const qEncoded = encodeURIComponent(searchQuery);
  const indexSort = (!searchQuery || category === 'modpacks' || category === 'maps') ? 'downloads' : 'relevance';
  const url = `https://api.modrinth.com/v2/search?query=${qEncoded}&facets=${facetsEncoded}&limit=24&index=${indexSort}`;

  const resp = await fetch(url);
  if (!resp.ok) {
    throw new Error(`Modrinth API status: ${resp.status}`);
  }
  const data = await resp.json();
  return data.hits || [];
}

async function searchCurseForge(query = '') {
  const plugins = currentCategory === 'plugins';
  const response = await invoke('search_curseforge', {
    query, category: currentCategory, minecraftVersion: plugins ? getServerMinecraftVersion() : getSelectedVersion()?.id || null,
    loader: plugins ? getServerPlatform() : getActiveLoader(),
  });
  return (response.data || []).map(project => ({
    project_id: `cf:${project.id}`, curseforge_id: project.id, source: 'curseforge',
    slug: project.slug, title: project.name, description: project.summary,
    author: (project.authors || []).map(author => author.name).join(', '),
    authors: project.authors || [],
    downloads: project.downloadCount, icon_url: project.logo?.thumbnailUrl,
    categories: (project.categories || []).map(category => category.name),
    blocked: project.allowModDistribution === false, website: project.links?.websiteUrl,
  }));
}

function makeCurseForgeLink(label, rawUrl, localized = false) {
  let url;
  try { url = new URL(rawUrl); } catch { /* Missing author profile. */ }
  if (!url || url.protocol !== 'https:' || !['curseforge.com', 'www.curseforge.com'].includes(url.hostname) || url.username || url.password) {
    const text = document.createElement('span'); setText(text, label, localized); return text;
  }
  const link = document.createElement('a');
  link.className = 'content-source-link'; link.href = url.href; setText(link, label, localized);
  link.addEventListener('click', event => {
    event.preventDefault();
    invoke('open_url_cmd', { url: url.href }).catch(error => toast(String(error), 'error'));
  });
  return link;
}

async function getProjectLatestFile(projectId, {category, version: mcVersion, loader}) {
  const fetchVersions = async (useFilters = true) => {
    let url = `https://api.modrinth.com/v2/project/${projectId}/version`;
    const params = [];
    if (useFilters) {
      if (category === 'plugins') {
        const compatible = pluginLoaders[loader];
        if (!compatible) throw new Error('Vanilla не поддерживает серверные плагины. Выбери Paper или Purpur.');
        params.push(`loaders=${encodeURIComponent(JSON.stringify(compatible))}`);
      } else if (isModdedCategory(category) && isSupportedModLoader(loader)) {
        params.push(`loaders=${encodeURIComponent(JSON.stringify([loader]))}`);
      }
      if (mcVersion && category !== 'maps') {
        params.push(`game_versions=${encodeURIComponent(JSON.stringify([mcVersion]))}`);
      }
    }
    if (params.length > 0) {
      url += '?' + params.join('&');
    }

    const resp = await fetch(url);
    if (!resp.ok) return [];
    const data = await resp.json();
    return Array.isArray(data) ? data : [];
  };

  let versions = await fetchVersions(true);
  // Only independent content may fall back to an unfiltered version.
  // A modpack for another game version or loader is not safe to install here.
  if (versions.length === 0 && ['shaders', 'resourcepacks', 'maps'].includes(category)) {
    versions = await fetchVersions(false);
  }

  if (versions.length === 0) {
    throw new Error(`Подходящий файл для версии ${mcVersion || 'игры'} не найден на Modrinth`);
  }

  // Match the CurseForge preference for stable plugin releases even if a beta is newer.
  const latest = category === 'plugins'
    ? versions.find(v => v.version_type === 'release' && v.files?.some(f => f.filename?.endsWith('.jar'))) || versions[0]
    : versions[0];
  if (!latest.files || latest.files.length === 0) {
    throw new Error('Файлы сборщика отсутствуют на Modrinth');
  }

  const compatibleFiles = category === 'plugins' ? latest.files.filter(f => f.filename?.toLowerCase().endsWith('.jar')) : latest.files;
  const primaryFile = compatibleFiles.find(f => f.primary) || compatibleFiles[0];
  if (!primaryFile) throw new Error('Для этой версии нет плагина в формате JAR');
  return {
    versionNumber: latest.version_number,
    filename: primaryFile.filename,
    url: primaryFile.url,
    size: primaryFile.size,
    sha512: primaryFile.hashes?.sha512,
  };
}

// ── Check if item is installed ───────────────────────────────

function escapeRegExp(string) {
  return string.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function findInstalledItem(project) {
  if (!installedContentCache || installedContentCache.length === 0) return null;

  const projectId = String(project.project_id || '');
  if (projectId) {
    const exact = installedContentCache.find(m => m.meta?.projectId && m.meta.projectId === projectId);
    if (exact) return exact;
  }

  const slug = (project.slug || '').toLowerCase().trim();
  const titleClean = (project.title || '').toLowerCase().replace(/[^a-z0-9]/g, '');
  const titleSlug = (project.title || '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');

  const slugRegex = slug ? new RegExp(`(^|[^a-z0-9])${escapeRegExp(slug)}([^a-z0-9]|$)`, 'i') : null;
  const titleSlugRegex = titleSlug && titleSlug !== slug ? new RegExp(`(^|[^a-z0-9])${escapeRegExp(titleSlug)}([^a-z0-9]|$)`, 'i') : null;

  return installedContentCache.find(m => {
    const fn = (m.filename || '').toLowerCase();
    const rawName = (m.name || '').toLowerCase();

    // 1. Check bounded slug match against filename or item name
    if (slugRegex && (slugRegex.test(fn) || slugRegex.test(rawName))) {
      return true;
    }

    // 2. Check bounded title-slug match
    if (titleSlugRegex && (titleSlugRegex.test(fn) || titleSlugRegex.test(rawName))) {
      return true;
    }

    // 3. Check stripped base name equality (e.g. "FastLeafDecay-1.20.jar" -> base "fastleafdecay")
    if (titleClean && titleClean.length > 2) {
      const baseClean = rawName.replace(/[-_+](v)?[0-9].*$/, '').replace(/[^a-z0-9]/g, '');
      if (baseClean === titleClean) {
        return true;
      }
    }

    return false;
  }) || null;
}

function isItemInstalled(project) {
  return !!findInstalledItem(project);
}

// ── Render Catalog ───────────────────────────────────────────

// Catalog results already fetched in this session, by everything the search depends on.
const catalogCache = new Map();
const CATALOG_CACHE_SIZE = 40;

function catalogKey(provider, category, query) {
  const server = category === 'plugins' ? `${getSelectedServerId()}:${getServerMinecraftVersion()}` : '';
  return JSON.stringify([provider, category, query.trim(), getSelectedVersion()?.id || '', getActiveLoader(), server]);
}

function rememberCatalog(key, items) {
  catalogCache.delete(key);
  catalogCache.set(key, items);
  if (catalogCache.size > CATALOG_CACHE_SIZE) catalogCache.delete(catalogCache.keys().next().value);
}

const sameProjects = (a, b) => a.length === b.length && a.every((item, i) => item.project_id === b[i].project_id && item.blocked === b[i].blocked);

export async function loadCatalog(query = '') {
  const grid = document.getElementById('mods-catalog-grid');
  const emptyState = document.getElementById('mods-catalog-empty');
  const loadingState = document.getElementById('mods-catalog-loading');
  if (!grid) return;
  const requestId = ++catalogRequestGeneration;
  const requestedCategory = currentCategory;
  const requestedProvider = currentProvider;
  updateContentBatch();
  const target = selectionTarget;

  if (requestedCategory === 'plugins' && (!pluginLoaders[getServerPlatform()] || !getSelectedServerId())) {
    grid.replaceChildren();
    if (emptyState) { emptyState.classList.remove('hidden'); setText(emptyState, 'Выбери версию сервера, чтобы увидеть плагины.'); }
    if (loadingState) loadingState.classList.add('hidden');
    return;
  }

  if (isModdedCategory(requestedCategory) && !isSupportedModLoader()) {
    grid.replaceChildren();
    if (emptyState) {
      emptyState.classList.remove('hidden');
      setText(emptyState, unsupportedModLoaderMessage(requestedCategory));
    }
    if (loadingState) loadingState.classList.add('hidden');
    return;
  }

  // Draws a list of results: a note when it is empty, otherwise the cards rising in one by one.
  const show = items => {
    if (loadingState) loadingState.classList.add('hidden');
    setHTML(grid, '');

    if (items.length === 0) {
      if (emptyState) {
        const meta = getCategoryMeta();
        emptyState.classList.remove('hidden');
        setText(emptyState, meta.emptyCatalog);
      }
      return;
    }
    if (emptyState) emptyState.classList.add('hidden');

    triggerTabAnimation(grid);

    const meta = getCategoryMeta();
    items.forEach(item => {
      const installed = isItemInstalled(item);
      const iconUrl = item.icon_url || 'assets/logo.png';
      const downloadsFormatted = (item.downloads > 999999)
        ? (item.downloads / 1000000).toFixed(1) + 'M'
        : (item.downloads > 999)
          ? (item.downloads / 1000).toFixed(0) + 'K'
          : item.downloads;

      const card = document.createElement('div');
      card.className = `mod-card ${installed ? 'installed' : ''}`;

      const cardTop = document.createElement('div');
      cardTop.className = 'mod-card-top';

      const img = document.createElement('img');
      img.className = 'mod-icon';
      img.src = iconUrl;
      img.alt = item.title || 'Icon';
      img.onerror = () => { img.src = 'assets/logo.png'; };
      cardTop.appendChild(img);

      const headerInfo = document.createElement('div');
      headerInfo.className = 'mod-header-info';

      const titleEl = document.createElement('div');
      titleEl.className = 'mod-title';
      setText(titleEl, item.title || 'Без названия', !item.title);
      setAttr(titleEl, 'title', item.title || '', false);
      if (item.source === 'curseforge' && item.website) {
        titleEl.classList.add('content-source-link');
        const projectLink = makeCurseForgeLink(item.title || 'Страница проекта', item.website, !item.title);
        titleEl.replaceChildren(projectLink);
      }
      headerInfo.appendChild(titleEl);

      const authorEl = document.createElement('div');
      authorEl.className = 'mod-author';
      setText(authorEl, 'автор: ');
      if (item.source === 'curseforge' && item.authors?.length) {
        item.authors.forEach((author, index) => {
          if (index) authorEl.append(', ');
          authorEl.appendChild(makeCurseForgeLink(author.name || 'Автор', author.url, !author.name));
        });
      } else {
        const authorSpan = document.createElement('span');
        setText(authorSpan, item.author || 'Неизвестен', !item.author);
        authorEl.appendChild(authorSpan);
      }
      headerInfo.appendChild(authorEl);

      cardTop.appendChild(headerInfo);
      card.appendChild(cardTop);

      const desc = document.createElement('p');
      desc.className = 'mod-desc';
      setText(desc, item.description || 'Описание отсутствует.', !item.description);
      card.appendChild(desc);

      const footer = document.createElement('div');
      footer.className = 'mod-card-footer';

      const stats = document.createElement('div');
      stats.className = 'mod-stats';

      const statDl = document.createElement('span');
      statDl.className = 'mod-stat mod-stat-downloads';
      setAttr(statDl, 'title', 'Скачиваний');
      setText(statDl, downloadsFormatted);
      stats.appendChild(statDl);

      const statCat = document.createElement('span');
      statCat.className = 'mod-stat';
      setAttr(statCat, 'title', 'Категория');
      setText(statCat, (item.categories && item.categories[0]) || meta.type);
      stats.appendChild(statCat);

      footer.appendChild(stats);

      const installBtn = document.createElement('button');
      installBtn.className = `btn-install-mod ${installed ? 'is-installed' : ''}`;
      const projectId = item.project_id || item.slug || '';
      const operationKey = contentOperationKey(target, projectId);
      const operation = activeContentInstallByProject.get(operationKey);
      installBtn.dataset.projectId = projectId;
      installBtn.dataset.operationKey = operationKey;
      installBtn.dataset.category = currentCategory;
      if (installed || item.blocked) selectedContent.delete(projectId);
      if (installed && !item.blocked) {
        setInstalledButtonLabels(installBtn);
      } else {
        setText(installBtn, 'Установить');
      }
      if (projectId && !installed && !item.blocked) {
        const actions = document.createElement('div');
        actions.className = 'content-actions';
        const check = document.createElement('label');
        check.className = 'check';
        const pick = document.createElement('input');
        pick.className = 'content-pick';
        pick.type = 'checkbox';
        pick.dataset.projectId = projectId;
        pick.setAttribute('aria-label', item.title || projectId);
        setAttr(check, 'title', 'Выбрать для установки');
        pick.addEventListener('change', () => {
          if (selectionTarget !== target) return;
          if (pick.checked) selectedContent.set(projectId, item);
          else selectedContent.delete(projectId);
          updateContentBatch();
        });
        check.appendChild(pick);
        actions.append(check, installBtn);
        footer.appendChild(actions);
      } else {
        footer.appendChild(installBtn);
      }

      card.appendChild(footer);
      if (item.blocked) {
        setText(installBtn, 'На CurseForge ↗');
        setAttr(installBtn, 'title', 'Автор разрешает загрузку только через CurseForge');
        installBtn.addEventListener('click', () => invoke('open_url_cmd', { url: item.website }).catch(error => toast(String(error), 'error')));
      } else if (projectId && !installed) {
        if (operation) applyInstallState(installBtn, operation);
        installBtn.addEventListener('click', async () => {
          if (selectionTarget !== target) return;
          if (installBtn.classList.contains('is-installed')) await uninstallFromCatalog(item, installBtn);
          else await installContent(item, installBtn);
        });
      } else if (projectId && installed) {
        installBtn.addEventListener('click', async () => {
          if (selectionTarget !== target) return;
          if (installBtn.classList.contains('is-installed')) await uninstallFromCatalog(item, installBtn);
          else await installContent(item, installBtn);
        });
      } else {
        installBtn.disabled = true;
      }

      grid.appendChild(card);
    });
    updateContentBatch();
  };

  // A list seen before in this session shows at once (switching tabs then animates a full list,
  // not a spinner); the fresh results replace it only when they differ.
  const key = catalogKey(requestedProvider, requestedCategory, query);
  const saved = catalogCache.get(key);
  if (saved) {
    show(saved);
  } else {
    setHTML(grid, '');
    if (loadingState) loadingState.classList.remove('hidden');
    if (emptyState) emptyState.classList.add('hidden');
  }

  try {
    const items = await (requestedProvider === 'curseforge' ? searchCurseForge(query) : searchModrinth(query));
    if (requestId !== catalogRequestGeneration || target !== selectionTarget) return;
    rememberCatalog(key, items);
    if (saved && sameProjects(saved, items)) return;
    show(items);
  } catch (err) {
    if (requestId !== catalogRequestGeneration || target !== selectionTarget) return;
    if (saved) return;   // the list from before stays on screen
    if (loadingState) loadingState.classList.add('hidden');
    if (emptyState) {
      emptyState.classList.remove('hidden');
      setText(emptyState, `Ошибка поиска: ${err.message || err}`);
    }
  }
}

// ── Install Content ──────────────────────────────────────────

async function installContent(project, buttonEl, batch = null) {
  const target = batch || contentTarget();
  const {category: requestedCategory, gameDir, subfolder, loader: targetLoader, version: targetGameVersion} = target;
  const plugins = requestedCategory === 'plugins';
  const projectId = project.project_id || project.slug || '';
  if (!projectId || project.blocked || (installingBatch && !batch)) return;
  const targetKey = JSON.stringify(target);
  const operationKey = contentOperationKey(targetKey, projectId);
  if (activeContentInstallByProject.has(operationKey)) {
    toast('Эта установка уже выполняется', 'info');
    return;
  }
  if (!gameDir) {
    toast('Папка игры не настроена', 'error');
    return;
  }
  if (plugins && !pluginLoaders[targetLoader]) {
    toast('Vanilla не поддерживает серверные плагины. Выбери Paper или Purpur.', 'warning');
    return;
  }
  if (plugins && (!subfolder || (!batch && !isServerInstalled()))) {
    toast('Сначала установи сервер выбранной версии', 'warning');
    return;
  }

  const meta = getCategoryMeta(requestedCategory);
  if (isModdedCategory(requestedCategory) && !isSupportedModLoader(targetLoader)) {
    toast(unsupportedModLoaderMessage(requestedCategory), 'warning');
    return;
  }

  const operationId = globalThis.crypto?.randomUUID?.() || `${Date.now()}-${Math.random().toString(16).slice(2)}`;
  const operation = {
    id: operationId,
    projectId,
    category: requestedCategory,
    key: operationKey,
    title: project.title || project.name || projectId,
    percent: 2,
    label: 'Поиск файла...',
    message: 'Поиск подходящего файла',
    currentFile: '',
  };
  activeContentInstalls.set(operationId, operation);
  activeContentInstallByProject.set(operationKey, operation);
  applyInstallState(buttonEl, operation);
  updateOperationButtons(operation);
  updateContentBatch();

  try {
    const needsDiff = project.source === 'curseforge' || ['maps', 'modpacks'].includes(requestedCategory);
    const beforeFiles = needsDiff
      ? new Set((await invoke('list_mods', { gameDir, subfolder, contentType: requestedCategory }).catch(() => [])).map(m => m.filename.toLowerCase()))
      : null;

    if (project.source === 'curseforge') {
      await invoke('install_curseforge', {
        operationId, gameDir, projectId: project.curseforge_id, category: requestedCategory,
        minecraftVersion: targetGameVersion || '', loader: targetLoader, subfolder,
        title: project.title || null,
      });
    } else {
      const fileInfo = await getProjectLatestFile(projectId, target);
      operation.currentFile = fileInfo.filename;
      operation.label = 'Подготовка...';
      operation.message = 'Подготовка загрузки';
      updateOperationButtons(operation);

      await invoke('download_mod_file', {
        operationId,
        gameDir,
        url: fileInfo.url,
        filename: fileInfo.filename,
        subfolder: requestedCategory === 'modpacks' ? (project.title || project.name || '') : subfolder,
        contentType: requestedCategory,
        minecraftVersion: targetGameVersion || null, loader: targetLoader,
        pluginHash: plugins ? fileInfo.sha512 : null,
      });
      if (!needsDiff && fileInfo.filename) {
        await invoke('save_content_metadata', {
          gameDir, contentType: requestedCategory, subfolder,
          entries: [{ filename: fileInfo.filename, meta: buildMetaPayload(project) }],
        }).catch(() => {});
      }
    }

    if (needsDiff && beforeFiles) {
      const afterList = await invoke('list_mods', { gameDir, subfolder, contentType: requestedCategory }).catch(() => []);
      const added = afterList.filter(m => !beforeFiles.has(m.filename.toLowerCase()));
      if (added.length) {
        const slugClean = (project.slug || '').toLowerCase();
        const titleClean = (project.title || '').toLowerCase().replace(/[^a-z0-9]/g, '');
        const primary = added.find(m => {
          const fn = m.filename.toLowerCase();
          const base = (m.name || '').toLowerCase().replace(/[^a-z0-9]/g, '');
          return (slugClean && fn.includes(slugClean)) || (titleClean && titleClean.length > 2 && base.includes(titleClean));
        }) || added[0];
        const metaPayload = buildMetaPayload(project);
        const entries = added.map(item => ({
          filename: item.filename,
          meta: item.filename === primary.filename ? metaPayload : { source: metaPayload.source },
        }));
        await invoke('save_content_metadata', { gameDir, contentType: requestedCategory, subfolder, entries }).catch(() => {});
      }
    }

    if (!batch) toast(`${meta.label} «${project.title}» успешно установлен!`, 'success');
    if (selectionTarget === targetKey) selectedContent.delete(projectId);
    operation.percent = 100;
    operation.label = '✓ Установлен';
    operation.message = 'Установка завершена';
    updateOperationButtons(operation);
    document.querySelectorAll('.btn-install-mod[data-project-id]').forEach(button => {
      if (button.dataset.operationKey === operationKey) {
        button.classList.remove('installing');
        button.parentElement?.querySelector('.check')?.remove();
        button.classList.add('is-installed');
        button.closest('.mod-card')?.classList.add('installed');
        button.removeAttribute('aria-busy');
        button.disabled = false;
        button.style.removeProperty('--install-progress');
        setInstalledButtonLabels(button);
      }
    });

    if (batch) return true;
    if (currentCategory === requestedCategory) {
      await refreshInstalledMods();
    } else {
      await updateAllContentCounts();
    }
  } catch (err) {
    console.error('Failed to install content:', err);
    toast(batch ? `${project.title} · ${err}` : `Ошибка установки: ${err}`, 'error');
    resetOperationButtons(operation);
  } finally {
    activeContentInstalls.delete(operationId);
    activeContentInstallByProject.delete(operationKey);
    updateContentBatch();
  }
}

async function uninstallFromCatalog(project, buttonEl) {
  const target = contentTarget();
  const { category: requestedCategory, gameDir, subfolder } = target;
  if (!gameDir) return;
  const meta = getCategoryMeta(requestedCategory);
  const match = findInstalledItem(project);
  if (!match) {
    toast('Файл не найден в установленных', 'warning');
    await refreshInstalledMods();
    loadCatalog(document.getElementById('mods-search-input')?.value || '');
    return;
  }
  buttonEl.disabled = true;
  try {
    await invoke('delete_mod', {
      gameDir,
      filename: match.filename,
      subfolder,
      contentType: requestedCategory,
    });
    toast(`${meta.label} «${project.title || match.name}» удален`, 'success');
    await refreshInstalledMods();
    if (currentTab === 'catalog') {
      loadCatalog(document.getElementById('mods-search-input')?.value || '');
    }
  } catch (err) {
    toast(`Ошибка при удалении: ${err}`, 'error');
    buttonEl.disabled = false;
  }
}

async function installSelectedContent() {
  if (installingBatch || activeContentInstalls.size || !selectedContent.size) return;
  // Resolve the destination once. Switching worlds must never redirect queued files.
  const batch = contentTarget();
  if (JSON.stringify(batch) !== selectionTarget) return updateContentBatch();
  if (!batch.gameDir) return toast('Папка игры не настроена', 'error');
  if (batch.category === 'plugins' && (!batch.subfolder || !isServerInstalled())) {
    return toast('Сначала установи сервер выбранной версии', 'warning');
  }
  const projects = [...selectedContent.values()];
  installingBatch = true;
  updateContentBatch();
  let installed = 0;
  try {
    if (batch.category === 'modpacks' && projects.length > 1) {
      const confirmed = await showConfirm({
        title: 'Установить несколько модпаков?',
        message: 'Модпаки используют общую папку игры. Их моды и настройки могут конфликтовать.',
        confirmText: 'Установить',
      });
      if (!confirmed) return;
    }
    // Modpacks update a shared manifest. Keep installs sequential, including mixed sources.
    for (const project of projects) {
      if (await installContent(project, null, batch)) installed++;
    }
    toast(`Установлено · ${installed} из ${projects.length}`, installed === projects.length ? 'success' : 'warning');
    await refreshInstalledMods();
  } finally {
    installingBatch = false;
    updateContentBatch();
  }
}

// ── Update Content Counts ────────────────────────────────────

export async function updateAllContentCounts() {
  const gameDir = getGameDir();
  if (!gameDir) return { mods: 0, shaders: 0, resourcepacks: 0, maps: 0, modpacks: 0, plugins: 0, total: 0 };

  const modsSubfolder = getModsSubfolder();
  const requestId = ++contentCountGeneration;
  try {
    const [mods, shaders, resourcepacks, maps, modpacks, plugins] = await Promise.all([
      invoke('list_mods', { gameDir, subfolder: modsSubfolder, contentType: 'mods' }).catch(() => []),
      invoke('list_mods', { gameDir, contentType: 'shaders' }).catch(() => []),
      invoke('list_mods', { gameDir, contentType: 'resourcepacks' }).catch(() => []),
      invoke('list_mods', { gameDir, contentType: 'maps' }).catch(() => []),
      invoke('list_mods', { gameDir, contentType: 'modpacks' }).catch(() => []),
      getSelectedServerId() && pluginLoaders[getServerPlatform()] ? invoke('list_mods', { gameDir, contentType: 'plugins', subfolder: getSelectedServerId() }).catch(() => []) : Promise.resolve([]),
    ]);

    const mCount = (mods || []).length;
    const sCount = (shaders || []).length;
    const rCount = (resourcepacks || []).length;
    const mapCount = (maps || []).length;
    const packCount = (modpacks || []).length;
    const pluginCount = (plugins || []).length;
    const total = mCount + sCount + rCount + mapCount + packCount + pluginCount;

    // Ignore an older scan that finished after the game directory changed or
    // after a newer reconciliation already started.
    if (requestId !== contentCountGeneration || gameDir !== getGameDir()) {
      return { mods: mCount, shaders: sCount, resourcepacks: rCount, maps: mapCount, modpacks: packCount, total };
    }

    // Update sidebar badge and tooltip
    const sidebarBadge = document.getElementById('sidebar-mods-count');
    const sidebarBtn = document.getElementById('btn-mods-manager');
    if (sidebarBadge) {
      setText(sidebarBadge, total);
    }
    if (sidebarBtn) {
      setAttr(sidebarBtn, 'title', `Всего файлов — ${total} · Моды ${mCount} · Шейдеры ${sCount} · Текстуры ${rCount} · Карты ${mapCount} · Модпаки ${packCount} · Плагины ${pluginCount}`);
    }

    // Update modal category chips count badges
    const chipMods = document.getElementById('chip-count-mods');
    const chipShaders = document.getElementById('chip-count-shaders');
    const chipPacks = document.getElementById('chip-count-resourcepacks');
    const chipMaps = document.getElementById('chip-count-maps');
    const chipModpacks = document.getElementById('chip-count-modpacks');
    if (chipMods) setText(chipMods, mCount);
    if (chipShaders) setText(chipShaders, sCount);
    if (chipPacks) setText(chipPacks, rCount);
    if (chipMaps) setText(chipMaps, mapCount);
    if (chipModpacks) setText(chipModpacks, packCount);
    const chipPlugins = document.getElementById('chip-count-plugins');
    if (chipPlugins) setText(chipPlugins, pluginCount);

    // Update modal installed tab count badge
    const countBadge = document.getElementById('installed-mods-count');
    if (countBadge) {
      const countMap = { mods: mCount, shaders: sCount, resourcepacks: rCount, maps: mapCount, modpacks: packCount, plugins: pluginCount };
      setText(countBadge, countMap[currentCategory] ?? 0);
    }

    return { mods: mCount, shaders: sCount, resourcepacks: rCount, maps: mapCount, modpacks: packCount, plugins: pluginCount, total };
  } catch (err) {
    console.error('Failed to scan content counts:', err);
    return { mods: 0, shaders: 0, resourcepacks: 0, maps: 0, modpacks: 0, total: 0 };
  }
}

function applyInstalledMeta(card, item) {
  const info = item.meta;
  const img = card.querySelector('.mod-icon');
  if (img) {
    img.src = safeIconUrl(info?.iconUrl);
    img.alt = info?.title || item.name || 'Icon';
  }
  const titleEl = card.querySelector('.mod-title');
  if (titleEl) {
    titleEl.textContent = info?.title || item.name;
    titleEl.title = item.filename;
  }
  const authorEl = card.querySelector('.mod-author');
  if (authorEl) {
    authorEl.replaceChildren();
    if (info?.author) {
      const label = document.createElement('span');
      setText(label, 'автор: ');
      const val = document.createElement('span');
      val.textContent = info.author;
      authorEl.append(label, val);
      authorEl.hidden = false;
    } else {
      authorEl.hidden = true;
    }
  }
  const descEl = card.querySelector('.mod-desc');
  if (descEl) {
    descEl.textContent = info?.description || item.filename;
  }
  const srcBadge = card.querySelector('.mod-source-badge');
  if (srcBadge) {
    const src = info?.source || 'local';
    srcBadge.dataset.source = src;
    setText(srcBadge, sourceLabel(src));
  }
}

async function enrichInstalledMetadata(category, gameDir, subfolder, list, listEl, requestId) {
  if (category === 'maps' || category === 'modpacks') return;
  const scopeKey = `${category}|${gameDir}|${subfolder || ''}`;
  const candidates = list
    .filter(item => {
      const key = `${scopeKey}|${item.filename.toLowerCase()}`;
      return !item.meta && !checkedMissingMeta.has(key) && !metaEnrichInFlight.has(key);
    })
    .slice(0, 100);
  if (!candidates.length) return;
  const keys = candidates.map(item => `${scopeKey}|${item.filename.toLowerCase()}`);
  keys.forEach(k => metaEnrichInFlight.add(k));
  try {
    const hashes = await invoke('compute_content_hashes', {
      gameDir, contentType: category, subfolder,
      filenames: candidates.map(item => item.filename),
    });
    const byHash = new Map();
    for (const item of candidates) {
      const sha1 = hashes?.[item.filename];
      if (sha1) {
        const listForHash = byHash.get(sha1) || [];
        listForHash.push(item);
        byHash.set(sha1, listForHash);
      }
    }
    const uniqueHashes = [...byHash.keys()];
    if (!uniqueHashes.length) {
      keys.forEach(k => checkedMissingMeta.add(k));
      return;
    }

    const verMap = {};
    for (let i = 0; i < uniqueHashes.length; i += 50) {
      const chunk = uniqueHashes.slice(i, i + 50);
      const verResp = await fetch('https://api.modrinth.com/v2/version_files', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ hashes: chunk, algorithm: 'sha1' }),
      });
      if (!verResp.ok) return;
      Object.assign(verMap, await verResp.json());
    }

    const projectIds = [...new Set(Object.values(verMap || {}).map(v => v?.project_id).filter(Boolean))];
    const projById = new Map();
    for (let i = 0; i < projectIds.length; i += 50) {
      const chunk = projectIds.slice(i, i + 50);
      const projResp = await fetch(`https://api.modrinth.com/v2/projects?ids=${encodeURIComponent(JSON.stringify(chunk))}`);
      if (!projResp.ok) return;
      const projList = await projResp.json();
      for (const proj of (Array.isArray(projList) ? projList : [])) {
        if (proj?.id) projById.set(proj.id, proj);
      }
    }

    // Mark checked only after the Modrinth lookup actually succeeded.
    keys.forEach(k => checkedMissingMeta.add(k));

    const toSave = [];
    for (const [sha1, version] of Object.entries(verMap || {})) {
      const proj = projById.get(version?.project_id);
      const matchedItems = byHash.get(sha1) || [];
      if (!proj || !matchedItems.length) continue;
      const metaEntry = {
        source: 'modrinth',
        projectId: proj.id || null,
        slug: proj.slug || null,
        title: proj.title || null,
        author: null,
        description: proj.description || null,
        iconUrl: proj.icon_url || null,
        downloads: Number.isFinite(Number(proj.downloads)) ? Math.round(Number(proj.downloads)) : null,
        category: proj.categories?.[0] || null,
        website: proj.slug ? `https://modrinth.com/${proj.project_type || 'mod'}/${proj.slug}` : null,
      };
      for (const item of matchedItems) {
        item.meta = metaEntry;
        const cached = installedContentCache.find(entry => entry.filename === item.filename);
        if (cached) cached.meta = metaEntry;
        toSave.push({ filename: item.filename, meta: metaEntry });
        const domList = document.getElementById('installed-mods-list');
        if (domList) {
          const card = [...domList.children].find(node => node.dataset.filename === item.filename);
          if (card) applyInstalledMeta(card, item);
        }
      }
    }
    if (toSave.length) {
      await invoke('save_content_metadata', { gameDir, contentType: category, subfolder, entries: toSave }).catch(() => {});
    }
  } catch (err) {
    console.warn('Metadata lookup skipped:', err);
  } finally {
    keys.forEach(k => metaEnrichInFlight.delete(k));
  }
}

// ── Installed Items List ─────────────────────────────────────

export async function refreshInstalledMods() {
  const requestId = ++installedRefreshGeneration;
  const requestedCategory = currentCategory;
  const gameDir = getGameDir();
  const subfolder = getActiveSubfolder();
  const listEl = document.getElementById('installed-mods-list');
  const countBadge = document.getElementById('installed-mods-count');
  const emptyEl = document.getElementById('installed-mods-empty');
  const meta = getCategoryMeta(requestedCategory);

  if (!gameDir) return;
  if (requestedCategory === 'plugins' && (!subfolder || !pluginLoaders[getServerPlatform()])) {
    installedContentCache = [];
    listEl.replaceChildren();
    setText(countBadge, '0');
    setText(emptyEl, 'Выбери версию сервера.');
    emptyEl.classList.remove('hidden');
    return;
  }

  try {
    const rawList = await invoke('list_mods', {
      gameDir,
      subfolder,
      contentType: requestedCategory,
    }) || [];

    if (
      requestId !== installedRefreshGeneration
      || requestedCategory !== currentCategory
      || subfolder !== getActiveSubfolder()
      || gameDir !== getGameDir()
    ) {
      return;
    }

    // Deduplicate by item.name to guarantee no duplicate rows appear
    const list = [];
    const seenNames = new Set();
    for (const item of rawList) {
      const k = item.name.toLowerCase();
      if (!seenNames.has(k)) {
        seenNames.add(k);
        list.push(item);
      }
    }

    installedContentCache = list;
    for (const [id, project] of selectedContent) {
      if (isItemInstalled(project)) selectedContent.delete(id);
    }
    updateContentBatch();

    if (countBadge) {
      setText(countBadge, list.length);
    }

    // Update toolbar counter & toggle-all button state
    const toolbarCount = document.getElementById('installed-toolbar-count');
    const btnToggleAllText = document.getElementById('btn-toggle-all-category-text');
    const btnToggleAll = document.getElementById('btn-toggle-all-category');

    if (toolbarCount) {
      setText(toolbarCount, `Установлено: ${list.length}`);
    }

    const hasEnabled = list.some(item => item.enabled);
    if (btnToggleAll) {
      btnToggleAll.disabled = list.length === 0;
      if (hasEnabled) {
        if (btnToggleAllText) setText(btnToggleAllText, `Отключить все`);
        setAttr(btnToggleAll, 'title', `Отключить все элементы (${list.length})`);
      } else {
        if (btnToggleAllText) setText(btnToggleAllText, `Включить все`);
        setAttr(btnToggleAll, 'title', `Включить все элементы (${list.length})`);
      }
    }

    // Update badges for all categories
    await updateAllContentCounts();
    if (requestId !== installedRefreshGeneration || currentCategory !== requestedCategory) return;
    updateCatalogInfoBadge();

    if (!listEl) return;
    setHTML(listEl, '');

    if (list.length === 0) {
      if (emptyEl) {
        emptyEl.classList.remove('hidden');
        setText(emptyEl, meta.emptyInstalled);
      }
      return;
    }

    if (emptyEl) emptyEl.classList.add('hidden');
    triggerTabAnimation(listEl);

    list.forEach(item => {
      const card = document.createElement('div');
      card.className = `mod-card installed-mod-card ${item.enabled ? '' : 'disabled'}`;
      card.dataset.filename = item.filename;

      const img = document.createElement('img');
      img.className = 'mod-icon';
      img.src = safeIconUrl(item.meta?.iconUrl);
      img.alt = item.meta?.title || item.name || 'Icon';
      img.loading = 'lazy';
      img.onerror = () => { img.onerror = null; img.src = 'assets/logo.png'; };
      card.appendChild(img);

      const headerInfo = document.createElement('div');
      headerInfo.className = 'mod-header-info';

      const titleEl = document.createElement('div');
      titleEl.className = 'mod-title';
      setText(titleEl, item.meta?.title || item.name, false);
      setAttr(titleEl, 'title', item.filename, false);
      headerInfo.appendChild(titleEl);

      const authorEl = document.createElement('div');
      authorEl.className = 'mod-author';
      if (item.meta?.author) {
        const lbl = document.createElement('span');
        setText(lbl, 'автор: ');
        const val = document.createElement('span');
        val.textContent = item.meta.author;
        authorEl.append(lbl, val);
      } else {
        authorEl.hidden = true;
      }
      headerInfo.appendChild(authorEl);

      if ((currentCategory === 'mods' || currentCategory === 'modpacks') && item.loader) {
        const loaderTag = document.createElement('span');
        loaderTag.className = `mod-loader-tag mod-loader-${item.loader}`;
        setText(loaderTag, item.loader === 'neoforge' ? 'NeoForge' : (item.loader === 'fabric' ? 'Fabric' : 'Forge'));
        headerInfo.appendChild(loaderTag);
      }
      card.appendChild(headerInfo);

      const descEl = document.createElement('p');
      descEl.className = 'mod-desc';
      descEl.textContent = item.meta?.description || item.filename;
      card.appendChild(descEl);

      const stats = document.createElement('div');
      stats.className = 'mod-stats';

      const sizeSpan = document.createElement('span');
      sizeSpan.className = 'mod-file-size';
      setText(sizeSpan, formatBytes(item.size));
      stats.appendChild(sizeSpan);

      if (item.modified) {
        const dateSpan = document.createElement('span');
        dateSpan.className = 'mod-file-date';
        const d = new Date(item.modified * 1000);
        dateSpan.textContent = d.toLocaleDateString(uiLocale());
        stats.appendChild(dateSpan);
      }

      const src = item.meta?.source || 'local';
      const sourceSpan = document.createElement('span');
      sourceSpan.className = 'mod-source-badge';
      sourceSpan.dataset.source = src;
      setText(sourceSpan, sourceLabel(src));
      stats.appendChild(sourceSpan);

      card.appendChild(stats);

      const actions = document.createElement('div');
      actions.className = 'installed-mod-actions';

      // Toggle switch (for all categories: mods, shaders, resourcepacks, maps, modpacks, and plugins)
      const labelSwitch = document.createElement('label');
      labelSwitch.className = 'switch';
      setAttr(labelSwitch, 'title', item.enabled ? `Отключить ${meta.label.toLowerCase()}` : `Включить ${meta.label.toLowerCase()}`);

      const toggle = document.createElement('input');
      toggle.type = 'checkbox';
      toggle.className = 'mod-toggle-input';
      toggle.checked = !!item.enabled;

      const sliderRound = document.createElement('span');
      sliderRound.className = 'slider-round';

      labelSwitch.appendChild(toggle);
      labelSwitch.appendChild(sliderRound);
      actions.appendChild(labelSwitch);

      toggle.addEventListener('change', async () => {
        toggle.disabled = true;
        delBtn.disabled = true;
        try {
          const nowEnabled = await invoke('toggle_mod', {
            gameDir,
            filename: item.filename,
            subfolder,
            contentType: requestedCategory,
          });
          toast(`${meta.label} «${item.meta?.title || item.name}» ${nowEnabled ? 'включен' : 'отключен'}`, 'info');
          await refreshInstalledMods();
        } catch (err) {
          toast(`Ошибка изменения статуса: ${err}`, 'error');
          toggle.checked = !toggle.checked;
        } finally {
          toggle.disabled = false;
          delBtn.disabled = false;
        }
      });

      // Text actions keep every content category consistent.
      const delBtn = document.createElement('button');
      delBtn.className = 'btn-delete-mod';
      setAttr(delBtn, 'title', `Удалить ${meta.label.toLowerCase()}`);
      setText(delBtn, 'Удалить');
      actions.appendChild(delBtn);

      card.appendChild(actions);

      // Delete button
      delBtn.addEventListener('click', async () => {
        delBtn.disabled = true;
        toggle.disabled = true;
        const ok = await showConfirm({
          title: `Удаление: ${meta.label}`,
          message: `Вы действительно хотите удалить ${meta.label.toLowerCase()} <b data-i18n-ignore>${escHtml(item.meta?.title || item.name)}</b> (${formatBytes(item.size)})?`,
          confirmText: 'Удалить',
          cancelText: 'Отмена',
          danger: true,
        });

        if (!ok) { delBtn.disabled = false; toggle.disabled = false; return; }

        try {
          await invoke('delete_mod', {
            gameDir,
            filename: item.filename,
            subfolder,
            contentType: requestedCategory,
          });
          toast(`${meta.label} «${item.meta?.title || item.name}» удален`, 'success');
          await refreshInstalledMods();
          if (currentTab === 'catalog') {
            loadCatalog(document.getElementById('mods-search-input')?.value || '');
          }
        } catch (err) {
          toast(`Ошибка при удалении: ${err}`, 'error');
        } finally {
          delBtn.disabled = false;
          toggle.disabled = false;
        }
      });

      listEl.appendChild(card);
    });

    enrichInstalledMetadata(requestedCategory, gameDir, subfolder, list, listEl, requestId);

  } catch (err) {
    if (requestId !== installedRefreshGeneration || currentCategory !== requestedCategory) return;
    console.error('Failed to list installed content:', err);
    if (emptyEl) {
      emptyEl.classList.remove('hidden');
      setText(emptyEl, `Ошибка загрузки списка: ${err}`);
    }
  }
}

// ── Update Folder Button & Search UI ─────────────────────────

function updateCategoryUI() {
  const meta = getCategoryMeta();
  const btnOpenFolder = document.getElementById('btn-mods-open-folder');
  const searchInput = document.getElementById('mods-search-input');
  document.getElementById('server-panel')?.classList.toggle('hidden', currentCategory !== 'plugins');
  document.getElementById('modal-mods').classList.toggle('plugins-vanilla', currentCategory === 'plugins' && getServerPlatform() === 'vanilla');
  currentProvider = localStorage.getItem(currentCategory === 'plugins' ? 'plugin_provider' : 'content_provider') === 'curseforge' ? 'curseforge' : 'modrinth';
  const provider = document.getElementById('content-provider');
  if (provider) provider.value = currentProvider;
  updateContentBatch();
  const tabLabel = document.getElementById('catalog-provider-label');
  if (tabLabel) setText(tabLabel, `Каталог ${providerName()}`);
  const loadingLabel = document.getElementById('mods-catalog-loading-label');
  if (loadingLabel) setText(loadingLabel, `Поиск на ${providerName()}...`);

  if (btnOpenFolder) {
    const label = document.getElementById('mods-open-folder-label');
    if (label) setText(label, meta.folderName);
    setAttr(btnOpenFolder, 'title', `Открыть папку ${meta.labelPlural.toLowerCase()} в Проводнике`);
  }
  if (searchInput) {
    setAttr(searchInput, 'placeholder', meta.placeholder.replaceAll('Modrinth', providerName()));
    searchInput.disabled = isModdedCategory() && !isSupportedModLoader();
  }

  updateCatalogInfoBadge();

  // Synchronize installed tab badge with active category chip immediately
  const countBadge = document.getElementById('installed-mods-count');
  const activeChip = document.getElementById(`chip-type-${currentCategory}`);
  const chipBadge = activeChip?.querySelector('.chip-count-badge');
  if (countBadge && chipBadge) {
    setText(countBadge, chipBadge.textContent);
  }
}

// ── Initialization ───────────────────────────────────────────

export function initModsManager() {
  initServerPanel();
  document.getElementById('content-install-selected').addEventListener('click', installSelectedContent);
  document.getElementById('content-clear-selected').addEventListener('click', () => {
    selectedContent.clear();
    updateContentBatch();
  });
  // Modrinth ↔ CurseForge: the old list fades out, then the catalog's name, the search and the new
  // list rise in.
  let providerSwap = 0;
  document.getElementById('content-provider')?.addEventListener('change', async event => {
    currentProvider = event.target.value === 'curseforge' ? 'curseforge' : 'modrinth';
    localStorage.setItem(currentCategory === 'plugins' ? 'plugin_provider' : 'content_provider', currentProvider);
    clearTimeout(searchDebounceTimer);
    const swap = ++providerSwap;
    const grid = document.getElementById('mods-catalog-grid');
    const fade = grid?.children.length && !matchMedia('(prefers-reduced-motion: reduce)').matches
      ? grid.animate([{ opacity: 1 }, { opacity: 0, translate: '0 -8px' }], { duration: 150, easing: 'ease-in', fill: 'forwards' })
      : null;
    await fade?.finished.catch(() => {});
    if (swap !== providerSwap) { fade?.cancel(); return; }
    updateCategoryUI();
    loadCatalog(document.getElementById('mods-search-input')?.value || '');
    fade?.cancel();
    // The search row rises as one piece, so the catalog select and the field stay level.
    riseIn([
      document.getElementById('catalog-provider-label'),
      document.querySelector('#panel-mods-catalog .search-row'),
      document.getElementById('mods-catalog-loading'),
      document.getElementById('mods-catalog-empty'),
    ], { step: 40, distance: 10 });
  });
  window.addEventListener('server-selection-change', async () => {
    updateContentBatch();
    if (currentCategory !== 'plugins') return;
    catalogRequestGeneration++;
    installedRefreshGeneration++;
    installedContentCache = [];
    document.getElementById('mods-catalog-grid').replaceChildren();
    document.getElementById('installed-mods-list').replaceChildren();
    updateCategoryUI();
    await updateAllContentCounts();
    if (currentCategory !== 'plugins') return;
    await refreshInstalledMods();
    if (currentCategory === 'plugins' && currentTab === 'catalog') loadCatalog(document.getElementById('mods-search-input')?.value || '');
  });
  if (!contentProgressListenerReady) {
    contentProgressListenerReady = true;
    listen('content-install-progress', ({ payload }) => {
      handleContentInstallProgress(payload);
    }).catch(error => {
      contentProgressListenerReady = false;
      console.error('Failed to initialize content progress listener:', error);
    });
  }

  const btnOpenModsModal = document.getElementById('btn-mods-manager');
  const modalMods = document.getElementById('modal-mods');
  const modalClose = document.getElementById('modal-mods-close');
  const tabCatalog = document.getElementById('tab-mods-catalog');
  const tabInstalled = document.getElementById('tab-mods-installed');
  const panelCatalog = document.getElementById('panel-mods-catalog');
  const panelInstalled = document.getElementById('panel-mods-installed');
  const searchInput = document.getElementById('mods-search-input');
  const btnOpenFolder = document.getElementById('btn-mods-open-folder');

  if (!modalMods) return;

  const closeModal = () => modalMods.classList.add('hidden');
  const openModal = async () => {
    modalMods.classList.remove('hidden');
    updateCategoryUI();
    await refreshInstalledMods();
    if (currentTab === 'catalog') {
      loadCatalog(searchInput?.value || '');
    }
  };

  if (btnOpenModsModal) {
    btnOpenModsModal.addEventListener('click', openModal);
  }

  if (modalClose) {
    modalClose.addEventListener('click', closeModal);
  }

  modalMods.addEventListener('click', (e) => {
    if (e.target === modalMods) closeModal();
  });

  // Category chips (Mods / Shaders / Resourcepacks / Maps / Modpacks)
  const chips = document.querySelectorAll('.category-chip');
  const selectCategory = async (chip) => {
    chips.forEach(c => c.classList.remove('active'));
    chip.classList.add('active');
    currentCategory = chip.dataset.type || 'mods';
    catalogRequestGeneration++;
    installedContentCache = [];
    clearTimeout(searchDebounceTimer);
    if (searchInput) searchInput.value = '';
    updateCategoryUI();
    if (modalMods.classList.contains('hidden')) return;
    if (currentTab === 'catalog') {
      triggerTabAnimation(panelCatalog);
      document.getElementById('mods-catalog-grid').replaceChildren();
      await refreshInstalledMods();
      if (currentCategory !== chip.dataset.type || currentTab !== 'catalog') return;
      loadCatalog('');
    } else {
      triggerTabAnimation(panelInstalled);
      await refreshInstalledMods();
    }
  };
  chips.forEach(chip => chip.addEventListener('click', () => selectCategory(chip)));
  window.addEventListener('open-plugin-catalog', async () => {
    const chip = document.getElementById('chip-type-plugins');
    if (!chip) return;
    await selectCategory(chip);
    tabCatalog?.click();
    await openModal();
  });
  window.addEventListener('open-curseforge-catalog', async () => {
    const chip = document.getElementById('chip-type-mods');
    if (!chip) return;
    localStorage.setItem('content_provider', 'curseforge');
    await selectCategory(chip);
    tabCatalog?.click();
    await openModal();
  });

  // Open folder button
  if (btnOpenFolder) {
    btnOpenFolder.addEventListener('click', async () => {
      const gameDir = getGameDir();
      const subfolder = getActiveSubfolder();
      if (!gameDir) return;
      try {
        await invoke('open_mods_folder', {
          gameDir,
          subfolder,
          contentType: currentCategory,
        });
      } catch (err) {
        toast(`Ошибка открытия папки: ${err}`, 'error');
      }
    });
  }

  // Tabs switching (Catalog vs Installed)
  if (tabCatalog && tabInstalled) {
    tabCatalog.addEventListener('click', () => {
      currentTab = 'catalog';
      tabCatalog.classList.add('active');
      tabInstalled.classList.remove('active');
      panelCatalog?.classList.remove('hidden');
      panelInstalled?.classList.add('hidden');
      triggerTabAnimation(panelCatalog);
      loadCatalog(searchInput?.value || '');
    });

    tabInstalled.addEventListener('click', () => {
      currentTab = 'installed';
      tabInstalled.classList.add('active');
      tabCatalog.classList.remove('active');
      panelInstalled?.classList.remove('hidden');
      panelCatalog?.classList.add('hidden');
      triggerTabAnimation(panelInstalled);
      refreshInstalledMods();
    });
  }

  // Debounced search input
  if (searchInput) {
    searchInput.addEventListener('input', () => {
      clearTimeout(searchDebounceTimer);
      searchDebounceTimer = setTimeout(() => {
        loadCatalog(searchInput.value);
      }, 350);
    });
  }

  // Toolbar: Toggle all in current category
  const btnToggleAllCategory = document.getElementById('btn-toggle-all-category');
  if (btnToggleAllCategory) {
    btnToggleAllCategory.addEventListener('click', async () => {
      const gameDir = getGameDir();
      const subfolder = getActiveSubfolder();
      if (!gameDir) return;

      const meta = getCategoryMeta();
      if (installedContentCache.length === 0) return;

      const hasEnabled = installedContentCache.some(i => i.enabled);
      const targetEnable = !hasEnabled;

      btnToggleAllCategory.disabled = true;
      try {
        await invoke('toggle_all_mods', {
          gameDir,
          contentType: currentCategory,
          subfolder,
          enable: targetEnable,
        });

        toast(`${meta.labelPlural} ${targetEnable ? 'включены' : 'отключены'}!`, 'success');
        await refreshInstalledMods();
      } catch (err) {
        toast(`Ошибка переключения: ${err}`, 'error');
      } finally {
        btnToggleAllCategory.disabled = false;
      }
    });
  }

  // Toolbar: Disable all content globally (mods, shaders, resourcepacks, maps, modpacks)
  const btnDisableAllGlobal = document.getElementById('btn-disable-all-global');
  if (btnDisableAllGlobal) {
    btnDisableAllGlobal.addEventListener('click', async () => {
      const ok = await showConfirm({
        title: 'Отключить весь контент',
        message: 'Вы действительно хотите отключить <b>все установленные моды, шейдеры, текстуры, карты и модпаки</b> сразу?',
        confirmText: 'Отключить всё',
        cancelText: 'Отмена',
        danger: true,
      });

      if (!ok) return;

      const gameDir = getGameDir();
      const subfolder = getActiveSubfolder();
      if (!gameDir) return;

      btnDisableAllGlobal.disabled = true;
      try {
        const count = await invoke('toggle_all_mods', {
          gameDir,
          contentType: 'all',
          subfolder,
          enable: false,
        });
        toast(`Весь контент успешно отключен (${count} элементов)!`, 'info');
        await refreshInstalledMods();
        await updateAllContentCounts();
      } catch (err) {
        toast(`Ошибка при отключении: ${err}`, 'error');
      } finally {
        btnDisableAllGlobal.disabled = false;
      }
    });
  }

  // Re-run search/installed check on version/loader change
  const verSelect = document.getElementById('version-select');
  const loaderSelect = document.getElementById('loader-select');

  const onEnvironmentChanged = async () => {
    if (selectionTarget !== JSON.stringify(contentTarget())) {
      installedContentCache = [];
      document.getElementById('mods-catalog-grid').replaceChildren();
    }
    updateCategoryUI();
    // Stop an in-flight response for the previous game profile from repainting the catalog.
    catalogRequestGeneration += 1;
    await updateAllContentCounts();
    if (!modalMods.classList.contains('hidden')) {
      await refreshInstalledMods();
      if (currentTab === 'catalog') {
        loadCatalog(searchInput?.value || '');
      }
    }
  };

  if (verSelect) {
    verSelect.addEventListener('change', onEnvironmentChanged);
  }
  if (loaderSelect) {
    loaderSelect.addEventListener('change', onEnvironmentChanged);
  }
  window.addEventListener('settings-saved', onEnvironmentChanged);
  // A chosen build has its own mods folder.
  window.addEventListener('build-changed', onEnvironmentChanged);

  // Initial UI state & content check
  updateCategoryUI();
  updateAllContentCounts().catch(console.error);
}
