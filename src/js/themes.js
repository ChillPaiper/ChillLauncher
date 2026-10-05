import { setText } from './i18n.js';
import { toast } from './toast.js';

const { invoke } = window.__TAURI__.core;
const STORAGE_KEY = 'chill_theme';
const CLASSIC_ART = 'assets/hero-island-v130.png';
const ART_THEME_IDS = new Set(['autumn', 'halloween', 'winter', 'new-year', 'spring', 'summer', 'end']);
const PALETTE_KEYS = [
  'bg', 'frame', 'sidebar', 'panel', 'panelAlt', 'border', 'text', 'muted',
  'accent', 'accentLight', 'accentInk', 'accentShadow', 'highlight', 'glow',
  'hero1', 'hero2', 'hero3',
];
const CSS_KEYS = {
  panelAlt: 'panel-alt', accentLight: 'accent-light', accentInk: 'accent-ink',
  accentShadow: 'accent-shadow', hero1: 'hero-1', hero2: 'hero-2', hero3: 'hero-3',
};

export const CLASSIC_THEME = {
  id: 'classic',
  name: 'Классика',
  color: '#a78bfa',
  light: '#c4b5fd',
  dark: '#8b71df',
  glow: 'rgba(167, 139, 250, 0.18)',
  shadowGlow: '0 12px 32px rgba(10, 9, 18, 0.24)',
  shadowGlowSm: '0 5px 18px rgba(10, 9, 18, 0.18)',
  particleRgb: [167, 139, 250],
};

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
  for (const key of PALETTE_KEYS) root.style.removeProperty(`--theme-${CSS_KEYS[key] || key}`);
  for (const key of [
    '--color-primary', '--color-primary-light', '--color-primary-dark',
    '--color-primary-deep', '--color-primary-glow', '--color-success',
    '--color-text', '--color-text-muted', '--color-bg', '--color-border',
    '--shadow-glow', '--shadow-glow-sm',
  ]) root.style.removeProperty(key);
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
    for (const key of PALETTE_KEYS) root.style.setProperty(`--theme-${CSS_KEYS[key] || key}`, p[key]);
    root.style.setProperty('--color-primary', p.accent);
    root.style.setProperty('--color-primary-light', p.accentLight);
    root.style.setProperty('--color-primary-dark', p.accentShadow);
    root.style.setProperty('--color-primary-deep', p.accentShadow);
    root.style.setProperty('--color-primary-glow', `color-mix(in srgb, ${p.glow} 25%, transparent)`);
    root.style.setProperty('--color-success', p.highlight);
    root.style.setProperty('--color-text', p.text);
    root.style.setProperty('--color-text-muted', p.muted);
    root.style.setProperty('--color-bg', p.bg);
    root.style.setProperty('--color-border', p.border);
    root.style.setProperty('--shadow-glow', `0 12px 32px color-mix(in srgb, ${p.glow} 20%, transparent)`);
    root.style.setProperty('--shadow-glow-sm', `0 5px 18px color-mix(in srgb, ${p.glow} 15%, transparent)`);
    root.dataset.theme = data.id;
    activeTheme = {
      ...data,
      color: p.accent, light: p.accentLight, dark: p.accentShadow,
      glow: p.glow, particleRgb: [1, 3, 5].map(i => parseInt(p.accent.slice(i, i + 2), 16)),
    };
  }
  const hero = document.getElementById('hero-art');
  if (hero) hero.src = artDataUrl || CLASSIC_ART;
  const heroWrap = document.getElementById('hero-art-wrap');
  if (heroWrap) {
    heroWrap.classList.remove('theme-art-enter');
    void heroWrap.offsetWidth;
    heroWrap.classList.add('theme-art-enter');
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
