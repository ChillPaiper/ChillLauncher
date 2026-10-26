import { setText } from './i18n.js';
import { toast } from './toast.js';

const { invoke } = window.__TAURI__.core;
const STORAGE_KEY = 'chill_theme';
// Seasonal themes are paused until their look is redone: only Classic can be used,
// the others are shown crossed out. A saved choice is kept for when they come back.
export const SEASONAL_THEMES_AVAILABLE = false;
const ART_THEME_IDS = new Set(['autumn', 'halloween', 'winter', 'new-year', 'spring', 'summer', 'end']);
const PALETTE_KEYS = [
  'bg', 'frame', 'sidebar', 'panel', 'panelAlt', 'border', 'text', 'muted',
  'accent', 'accentLight', 'accentInk', 'accentShadow', 'highlight', 'glow',
  'hero1', 'hero2', 'hero3',
];
// Palette keys from the theme files mapped to the CSS tokens in styles/base.css.
const TOKENS = {
  bg: '--bg', frame: '--frame', sidebar: '--rail', panel: '--panel', panelAlt: '--panel-2',
  text: '--text', muted: '--muted', accent: '--accent', accentLight: '--accent-light',
  accentInk: '--accent-ink', accentShadow: '--accent-deep', glow: '--glow',
  hero1: '--hero-1', hero2: '--hero-2', hero3: '--hero-3',
};

export const CLASSIC_THEME = { id: 'classic', name: 'Классика' };

export const THEME_CATALOG = [
  { id: 'classic', name: 'Классика', description: 'Знакомый лесной стиль ChillLauncher.' },
  { id: 'autumn', name: 'Осень', description: 'Тёплая листва, медь и янтарный свет.' },
  { id: 'halloween', name: 'Хэллоуин', description: 'Тёмная ночь, тыквы и фиолетовые огни.' },
  { id: 'winter', name: 'Зима', description: 'Морозная синева и мягкий снег.' },
  { id: 'new-year', name: 'Новый год', description: 'Хвойный лес, гирлянды и праздничное золото.' },
  { id: 'spring', name: 'Весна', description: 'Свежая зелень и цветение.' },
  { id: 'summer', name: 'Лето', description: 'Солнце, луг и яркое небо.' },
  { id: 'end', name: 'Энд', description: 'Эндерняк, обсидиан и дракон над пустотой.' },
];

let activeTheme = CLASSIC_THEME;
let installed = new Set();
const subscribers = new Set();
let busyThemeId = null;
let upgradingThemeId = null;
const checkedThemes = new Map();
const UPDATE_INTERVAL = 15 * 60 * 1000;
const refreshes = new Map();
let draft = null;
let saving = false;

export function beginThemeSettings() {
  draft = { id: activeTheme.id, deleted: new Set() };
  renderThemeGallery();
}

export function discardThemeSettings() {
  if (saving) return;
  draft = null;
  renderThemeGallery();
}

export async function prepareThemeSettings() {
  if (busyThemeId || saving) throw new Error('Дождитесь загрузки темы');
  saving = true;
  renderThemeGallery();
  try {
    const id = draft?.id || activeTheme.id;
    if (id === 'classic') return { data: CLASSIC_THEME, art: null };
    if (refreshes.has(id)) await refreshes.get(id);
    const data = await invoke('read_theme', { id });
    const art = await invoke('read_theme_art', { id });
    if (!hasValidPalette(data, id) || typeof art !== 'string' || !art.startsWith('data:image/png;base64,')) throw new Error('Скачанная тема повреждена');
    return { data, art };
  } catch (error) {
    unlockThemeSettings();
    throw error;
  }
}

export function unlockThemeSettings() {
  saving = false;
  renderThemeGallery();
}

export async function commitThemeSettings(prepared) {
  const deleted = draft?.deleted || new Set();
  if (activeTheme.id !== prepared.data.id) applyTheme(prepared.data, prepared.art);
  localStorage.setItem(STORAGE_KEY, prepared.data.id);
  draft = null;
  for (const id of deleted) {
    try {
      await invoke('delete_theme', { id });
      installed.delete(id);
      checkedThemes.delete(id);
    } catch (error) { toast(`Не удалось изменить тему: ${error}`, 'error'); }
  }
  unlockThemeSettings();
}

function hasValidPalette(data, id) {
  return data?.id === id && data.version === 1 && data.palette &&
    PALETTE_KEYS.every(key => /^#[0-9a-fA-F]{6}$/.test(data.palette[key] || ''));
}

function clearThemeProperties() {
  const root = document.documentElement;
  for (const token of Object.values(TOKENS)) root.style.removeProperty(token);
  root.style.removeProperty('--line');
}

export function getActiveTheme() { return activeTheme; }

export function onThemeChange(cb) {
  if (typeof cb !== 'function') return () => {};
  subscribers.add(cb);
  cb(activeTheme);
  return () => subscribers.delete(cb);
}

export function applyTheme(data = CLASSIC_THEME, artDataUrl = null) {
  const root = document.documentElement;
  if (data?.id !== 'classic' && !hasValidPalette(data, data?.id)) {
    throw new Error('Неверный файл темы');
  }
  if (artDataUrl !== null && (typeof artDataUrl !== 'string' ||
      !artDataUrl.startsWith('data:image/png;base64,'))) {
    throw new Error('Неверное изображение темы');
  }
  clearThemeProperties();
  if (data.id === 'classic') {
    delete root.dataset.theme;
    activeTheme = CLASSIC_THEME;
  } else {
    const p = data.palette;
    for (const [key, token] of Object.entries(TOKENS)) root.style.setProperty(token, p[key]);
    // Theme borders were drawn for card outlines; the 1.8.5 layout uses hairlines.
    root.style.setProperty('--line', `color-mix(in srgb, ${p.border} 45%, ${p.panel})`);
    root.dataset.theme = data.id;
    activeTheme = data;
  }
  for (const cb of subscribers) cb(activeTheme);
  renderThemeGallery();
}

function makeElement(tag, className, text) {
  const element = document.createElement(tag);
  element.className = className;
  if (text != null) setText(element, text);
  return element;
}

function makeButton(label, action, id, className = '') {
  const button = makeElement('button', `theme-action ${className}`, label);
  button.type = 'button';
  button.dataset.action = action;
  button.dataset.themeId = id;
  button.disabled = saving || busyThemeId !== null || upgradingThemeId === id || refreshes.has(id);
  return button;
}

export function renderThemeGallery() {
  const gallery = document.getElementById('theme-gallery');
  if (!gallery) return;
  const fragment = document.createDocumentFragment();
  for (const theme of THEME_CATALOG) {
    const isClassic = theme.id === 'classic';
    if (!isClassic && !SEASONAL_THEMES_AVAILABLE) {
      fragment.appendChild(renderUnavailableCard(theme));
      continue;
    }
    const deleted = draft?.deleted.has(theme.id);
    const isInstalled = isClassic || (installed.has(theme.id) && !deleted);
    const isActive = (draft?.id || activeTheme.id) === theme.id;
    const card = makeElement('article', `theme-card${isActive ? ' is-active' : ''}`);
    card.dataset.themeId = theme.id;
    const preview = makeElement('div', 'theme-card-preview');
    preview.setAttribute('aria-hidden', 'true');
    const body = makeElement('div', 'theme-card-copy');
    body.append(
      makeElement('strong', 'theme-card-title', theme.name),
      makeElement('p', 'theme-card-description', theme.description),
    );
    const status = busyThemeId === theme.id ? 'Загрузка...' :
      upgradingThemeId === theme.id ? 'Обновление...' :
      deleted ? 'Будет удалена' : isActive ? (draft && theme.id !== activeTheme.id ? 'Выбрана' : 'Активна') : isClassic ? 'Встроена' : isInstalled ? 'Скачана' : 'На сервере';
    body.appendChild(makeElement('span', 'theme-card-status', status));
    const actions = makeElement('div', 'theme-card-actions');
    if (!isActive) actions.appendChild(makeButton(busyThemeId === theme.id ? 'Подождите...' :
      isInstalled ? 'Выбрать' : 'Скачать и выбрать',
      isInstalled ? 'select' : 'download', theme.id));
    if (!isClassic && isInstalled) actions.appendChild(makeButton('Удалить', 'delete', theme.id, 'theme-action-secondary'));
    card.append(preview, body, actions);
    fragment.appendChild(card);
  }
  gallery.replaceChildren(fragment);
}

function renderUnavailableCard(theme) {
  const card = makeElement('article', 'theme-card is-disabled');
  card.dataset.themeId = theme.id;
  card.setAttribute('aria-disabled', 'true');
  const preview = makeElement('div', 'theme-card-preview');
  preview.setAttribute('aria-hidden', 'true');
  const body = makeElement('div', 'theme-card-copy');
  body.append(
    makeElement('s', 'theme-card-title', theme.name),
    makeElement('span', 'theme-card-status', 'Недоступна'),
  );
  card.append(preview, body);
  return card;
}

async function selectTheme(id, checkUpdate = true) {
  if (id === 'classic') {
    applyTheme(CLASSIC_THEME);
  } else {
    const data = await invoke('read_theme', { id });
    const artDataUrl = await invoke('read_theme_art', { id });
    if (!hasValidPalette(data, id)) throw new Error('Скачанная тема повреждена');
    if (ART_THEME_IDS.has(id) && !artDataUrl) throw new Error('Не найдено изображение темы');
    applyTheme(data, artDataUrl);
  }
  localStorage.setItem(STORAGE_KEY, id);
  if (id !== 'classic' && checkUpdate) refreshTheme(id);
}

function refreshTheme(id) {
  if (Date.now() - (checkedThemes.get(id) || 0) < UPDATE_INTERVAL || refreshes.has(id)) return;
  checkedThemes.set(id, Date.now());
  const pending = (async () => {
    try {
      const changed = await invoke('refresh_theme', { id });
      if (changed && installed.has(id) && localStorage.getItem(STORAGE_KEY) === id) {
        await selectTheme(id, false);
      }
    } catch (error) {
      console.warn('Theme update is unavailable; keeping the downloaded theme:', error);
    } finally {
      refreshes.delete(id);
      renderThemeGallery();
    }
  })();
  refreshes.set(id, pending);
  renderThemeGallery();
}

async function handleThemeAction(event) {
  const button = event.target.closest('button[data-action][data-theme-id]');
  if (!button || busyThemeId || saving || !draft) return;
  const { action, themeId: id } = button.dataset;
  if (upgradingThemeId === id || refreshes.has(id)) return;
  if (!THEME_CATALOG.some(theme => theme.id === id)) return;
  if (id !== 'classic' && !SEASONAL_THEMES_AVAILABLE) return;
  busyThemeId = id;
  const session = draft;
  renderThemeGallery();
  try {
    if (action === 'download') {
      const data = await invoke('download_theme', { id });
      if (!hasValidPalette(data, id)) throw new Error('Сервер вернул неверную тему');
      installed.add(id);
      checkedThemes.set(id, Date.now());
      if (draft === session) {
        draft.deleted.delete(id);
        draft.id = id;
      }
      toast('Изменения применяются после нажатия «Сохранить настройки».', 'info');
    } else if (action === 'select') {
      draft.id = id;
    } else if (action === 'delete' && id !== 'classic') {
      draft.deleted.add(id);
      if (draft.id === id) draft.id = 'classic';
    }
  } catch (error) {
    try { installed = new Set(await invoke('list_theme_cache')); } catch { /* Keep the last known state. */ }
    toast(`Не удалось изменить тему: ${String(error)}`, 'error');
  } finally {
    busyThemeId = null;
    renderThemeGallery();
  }
}

async function upgradeSavedTheme(id) {
  if (!ART_THEME_IDS.has(id)) return false;
  try {
    const cached = await invoke('read_theme', { id });
    if (!hasValidPalette(cached, id)) return false;
  } catch {
    return false;
  }
  upgradingThemeId = id;
  renderThemeGallery();
  void (async () => {
    try {
      await invoke('download_theme', { id });
      installed.add(id);
      checkedThemes.set(id, Date.now());
      if (localStorage.getItem(STORAGE_KEY) === id) await selectTheme(id);
    } catch (error) {
      console.warn('Saved theme artwork could not be updated:', error);
    } finally {
      upgradingThemeId = null;
      renderThemeGallery();
    }
  })();
  return true;
}

export async function initThemes() {
  applyTheme(CLASSIC_THEME);
  document.getElementById('theme-gallery')?.addEventListener('click', handleThemeAction);
  if (!SEASONAL_THEMES_AVAILABLE) return;
  try {
    installed = new Set(await invoke('list_theme_cache'));
  } catch (error) {
    console.warn('Could not read installed themes:', error);
  }
  const saved = localStorage.getItem(STORAGE_KEY);
  if (saved && saved !== 'classic' && installed.has(saved)) {
    try {
      await selectTheme(saved);
    } catch (error) {
      console.warn('Saved theme is unavailable:', error);
      localStorage.setItem(STORAGE_KEY, 'classic');
    }
  } else if (saved && saved !== 'classic') {
    if (!(await upgradeSavedTheme(saved))) localStorage.setItem(STORAGE_KEY, 'classic');
  }
  renderThemeGallery();
  const checkActive = () => {
    if (!document.hidden && activeTheme.id !== 'classic') refreshTheme(activeTheme.id);
  };
  document.addEventListener('visibilitychange', checkActive);
  setInterval(checkActive, UPDATE_INTERVAL);
}
