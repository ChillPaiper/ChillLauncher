// Appearance: the colors, font and home screen chosen on the Оформление page.
//
// For coders: DEFAULT_COLORS is the palette the launcher ships with. The page sets only these four
// colors; the rest of the palette is derived from them in applyColors(). Any combination is
// allowed, so people can experiment; "Вернуть" brings the shipped palette back.
// The home screen itself can be replaced by a page of one's own: see home-custom.js.

import { t } from './i18n.js';
import { initLookEffects } from './look-effects.js';
import { initLibrary } from './look-library.js';
import { toast } from './toast.js';
import { FITS, setHomePicture, setHomePictureBlur, setHomePictureFit } from './home-picture.js';

const { invoke } = window.__TAURI__.core;

export const DEFAULT_COLORS = { bg: '#0f1011', panel: '#161719', text: '#f7f8f8', accent: '#4593ff' };
const COLOR_KEYS = ['bg', 'panel', 'text', 'accent'];
// Palette variables this module sets; removing them returns the stylesheet's own values.
const VARIABLES = ['--bg', '--frame', '--rail', '--panel', '--panel-2', '--text', '--accent',
  '--accent-light', '--accent-deep', '--accent-ink', '--glow'];
const HEX = /^#?([0-9a-f]{6})$/i;
const FONT_LIMIT = 3 * 1024 * 1024;
const PICTURE_LIMIT = 10 * 1024 * 1024;

let baseFont = '';
let customFont = false;
let currentFace = null;

// The library contains only visual settings, never game paths or account data.
const LOOK_KEYS = ['appearance_colors', 'appearance_font_name', 'home_picture_name',
  'home_picture_blur', 'home_picture_fit', 'home_show_skin', 'home_show_stats',
  'skin_motion', 'home_custom', 'look_rgb', 'look_gradient', 'look_snow'];

function read(key) {
  try { return localStorage.getItem(key); } catch { return null; }
}

function write(key, value) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch { /* storage is unavailable; the choice lasts until the launcher closes */ }
}

function channels(hex) {
  return [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16));
}

function mix(from, to, weight) {
  const a = channels(from), b = channels(to);
  return '#' + a.map((v, i) => Math.round(v + (b[i] - v) * weight).toString(16).padStart(2, '0')).join('');
}

function luminance(hex) {
  const [r, g, b] = channels(hex).map(v => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

// WCAG contrast ratio, from 1 to 21.
export function contrast(a, b) {
  const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (light + 0.05) / (dark + 0.05);
}

// Text on accent-colored buttons: the launcher's dark ink, or white on a dark accent.
export function inkFor(accent) {
  return contrast(accent, '#04101f') >= contrast(accent, '#ffffff') ? '#04101f' : '#ffffff';
}

// '#4593FF', '4593ff' → '#4593ff'; anything else → null.
export function normalizeHex(value) {
  const match = HEX.exec(String(value).trim());
  return match ? `#${match[1].toLowerCase()}` : null;
}

// Sets the palette as CSS variables; everything else is derived from these, as in base.css.
export function applyColors(colors) {
  const style = document.documentElement.style;
  style.setProperty('--bg', colors.bg);
  style.setProperty('--frame', mix(colors.bg, '#000000', 0.25));
  style.setProperty('--rail', mix(colors.bg, '#000000', 0.25));
  style.setProperty('--panel', colors.panel);
  style.setProperty('--panel-2', mix(colors.panel, '#ffffff', 0.04));
  style.setProperty('--text', colors.text);
  style.setProperty('--accent', colors.accent);
  style.setProperty('--accent-light', mix(colors.accent, '#ffffff', 0.45));
  style.setProperty('--accent-deep', mix(colors.accent, '#000000', 0.25));
  style.setProperty('--accent-ink', inkFor(colors.accent));
  style.setProperty('--glow', mix(colors.accent, '#000000', 0.6));
}

function storedColors() {
  try {
    const saved = JSON.parse(read('appearance_colors') || 'null');
    if (!saved) return null;
    const colors = Object.fromEntries(COLOR_KEYS.map(key => [key, normalizeHex(saved[key] || '')]));
    return COLOR_KEYS.every(key => colors[key]) ? colors : null;
  } catch {
    return null;
  }
}

function toBase64(bytes) {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

function fromBase64(data, type) {
  const binary = atob(data);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
  return new Blob([bytes], { type });
}

const pictureBlur = () => Math.min(100, Math.max(0, Number(read('home_picture_blur')) || 0));
const pictureFit = () => (FITS.includes(read('home_picture_fit')) ? read('home_picture_fit') : 'cover');

// Shows the picture the launcher keeps for home, or none.
async function loadPicture() {
  const picture = await invoke('read_home_picture');
  await setHomePicture(picture ? fromBase64(picture.data, picture.mime) : null, { blur: pictureBlur(), fit: pictureFit() });
  return Boolean(picture);
}

// Loads the font the user chose (kept by the launcher) under the name ChillCustom, or drops it.
async function applyFont(font) {
  const root = document.documentElement;
  if (!baseFont) baseFont = getComputedStyle(root).getPropertyValue('--font-ui').trim();
  if (!font) {
    if (currentFace) document.fonts.delete(currentFace);
    currentFace = null;
    root.style.removeProperty('--font-ui');
    customFont = false;
    return;
  }
  const face = new FontFace('ChillCustom', `url(data:application/octet-stream;base64,${font.data}) format('${font.format}')`);
  await face.load();
  if (currentFace) document.fonts.delete(currentFace);
  currentFace = face;
  document.fonts.add(face);
  root.style.setProperty('--font-ui', `'ChillCustom', ${baseFont}`);
  customFont = true;
}

// The home picture's parts: the character and the play numbers (the picture itself is home-skin.js).
function showHome() {
  const side = document.getElementById('home-side');
  if (!side) return;
  side.classList.toggle('hide-skin', read('home_show_skin') === 'false');
  side.classList.toggle('hide-stats', read('home_show_stats') === 'false');
}

export function initAppearance() {
  const colors = storedColors();
  if (colors) applyColors(colors);
  showHome();
  const fontReady = invoke('read_custom_font')
    .then(font => applyFont(font))
    .catch(error => console.warn('Custom font is unavailable:', error));
  let hasPicture = false;
  const pictureReady = loadPicture()
    .then(found => { hasPicture = found; })
    .catch(error => console.warn('Home picture is unavailable:', error));

  const page = document.getElementById('modal-look');
  if (!page) return;
  let refreshEffects = () => {};
  invoke('appearance_effects').then(effects => {
    refreshEffects = initLookEffects(read, write, effects);
  }).catch(error => console.warn('Appearance effects unavailable', error));
  const pickers = Object.fromEntries(COLOR_KEYS.map(key => [key, document.getElementById(`look-${key}`)]));
  const hexes = Object.fromEntries(COLOR_KEYS.map(key => [key, document.getElementById(`look-${key}-hex`)]));
  const fontStatus = document.getElementById('look-font-status');
  const fontInput = document.getElementById('look-font-input');
  const fontPick = document.getElementById('btn-look-font');
  const fontReset = document.getElementById('btn-look-font-reset');
  const motion = document.getElementById('look-motion');
  const showSkin = document.getElementById('look-show-skin');
  const showStats = document.getElementById('look-show-stats');
  const pictureStatus = document.getElementById('look-picture-status');
  const pictureInput = document.getElementById('look-picture-input');
  const picturePick = document.getElementById('btn-look-picture');
  const pictureReset = document.getElementById('btn-look-picture-reset');
  const blur = document.getElementById('look-blur');
  const blurTrack = document.getElementById('look-blur-track');
  const blurValue = document.getElementById('look-blur-value');
  const pictureFitSelect = document.getElementById('look-picture-fit');
  const customHome = document.getElementById('look-custom-home');

  const current = () => storedColors() || { ...DEFAULT_COLORS };
  const showColor = (key, value) => {
    pickers[key].value = value;
    pickers[key].parentElement.style.setProperty('--swatch', value);
    if (document.activeElement !== hexes[key]) hexes[key].value = value.toUpperCase();
  };
  const setColor = (key, value) => {
    const next = { ...current(), [key]: value };
    write('appearance_colors', JSON.stringify(next));
    applyColors(next);
    showColor(key, value);
    window.dispatchEvent(new CustomEvent('palette-changed'));
  };
  const updateFontStatus = () => {
    fontStatus.textContent = customFont ? (read('appearance_font_name') || t('Свой шрифт')) : 'Tektur';
    fontReset.hidden = !customFont;
  };
  const showBlur = value => {
    blur.value = value;
    blurTrack.style.setProperty('--ram-p', value / 100);
    blurValue.textContent = `${value} %`;
  };
  // A custom home page replaces the character and the numbers, so their settings rest meanwhile.
  const updateHomeRows = () => {
    for (const control of [showSkin, showStats, motion]) control.disabled = customHome.checked;
  };
  const updatePictureStatus = () => {
    pictureStatus.textContent = hasPicture ? (read('home_picture_name') || t('Своя картинка')) : '';
    pictureReset.hidden = !hasPicture;
    blur.disabled = !hasPicture;
    pictureFitSelect.disabled = !hasPicture;
  };
  const syncFields = () => {
    const palette = current();
    for (const key of COLOR_KEYS) showColor(key, palette[key]);
    updateFontStatus();
    motion.value = read('skin_motion') || '15';
    showSkin.checked = read('home_show_skin') !== 'false';
    showStats.checked = read('home_show_stats') !== 'false';
    showBlur(pictureBlur());
    pictureFitSelect.value = pictureFit();
    updatePictureStatus();
    customHome.checked = read('home_custom') === 'true';
    updateHomeRows();
  };

  for (const key of COLOR_KEYS) {
    pickers[key].addEventListener('input', () => setColor(key, pickers[key].value));
    hexes[key].addEventListener('input', () => {
      const value = normalizeHex(hexes[key].value);
      if (value) setColor(key, value);
    });
    // A half-typed value goes back to the color in use.
    hexes[key].addEventListener('change', () => { hexes[key].value = current()[key].toUpperCase(); });
    hexes[key].addEventListener('keydown', event => { if (event.key === 'Enter') hexes[key].blur(); });
  }

  document.getElementById('btn-look-colors-reset').addEventListener('click', () => {
    write('appearance_colors', null);
    for (const name of VARIABLES) document.documentElement.style.removeProperty(name);
    syncFields();
    window.dispatchEvent(new CustomEvent('palette-changed'));
  });

  fontPick.addEventListener('click', () => fontInput.click());
  fontInput.addEventListener('change', async () => {
    const file = fontInput.files?.[0];
    fontInput.value = '';
    if (!file) return;
    if (file.size > FONT_LIMIT) {
      toast(t('Шрифт больше 3 МБ.'), 'error');
      return;
    }
    fontPick.disabled = true;
    let saved = false;
    try {
      await invoke('save_custom_font', { data: toBase64(new Uint8Array(await file.arrayBuffer())) });
      saved = true;
      await applyFont(await invoke('read_custom_font'));
      write('appearance_font_name', file.name);
    } catch (error) {
      // A rejected file leaves the current font alone. A file the launcher kept but the engine
      // cannot draw has already replaced the old one, so it goes and Tektur comes back.
      if (saved) {
        await invoke('remove_custom_font').catch(() => {});
        await applyFont(null);
        write('appearance_font_name', null);
      }
      toast(`${t('Не удалось загрузить шрифт')}: ${error?.message || error}`, 'error');
    } finally {
      fontPick.disabled = false;
      updateFontStatus();
    }
  });
  fontReset.addEventListener('click', async () => {
    try {
      await invoke('remove_custom_font');
      write('appearance_font_name', null);
      await applyFont(null);
      updateFontStatus();
    } catch (error) {
      toast(`${t('Не удалось вернуть шрифт')}: ${error}`, 'error');
    }
  });

  picturePick.addEventListener('click', () => pictureInput.click());
  pictureInput.addEventListener('change', async () => {
    const file = pictureInput.files?.[0];
    pictureInput.value = '';
    if (!file) return;
    if (file.size > PICTURE_LIMIT) {
      toast(t('Картинка больше 10 МБ.'), 'error');
      return;
    }
    picturePick.disabled = true;
    try {
      await invoke('save_home_picture', { data: toBase64(new Uint8Array(await file.arrayBuffer())) });
      write('home_picture_name', file.name);
      hasPicture = await loadPicture();
    } catch (error) {
      toast(`${t('Не удалось загрузить картинку')}: ${error?.message || error}`, 'error');
    } finally {
      picturePick.disabled = false;
      updatePictureStatus();
    }
  });
  pictureReset.addEventListener('click', async () => {
    try {
      await invoke('remove_home_picture');
      write('home_picture_name', null);
      hasPicture = false;
      await setHomePicture(null);
      updatePictureStatus();
    } catch (error) {
      toast(`${t('Не удалось убрать картинку')}: ${error}`, 'error');
    }
  });
  blur.addEventListener('input', () => {
    const value = Number(blur.value);
    showBlur(value);
    write('home_picture_blur', String(value));
    setHomePictureBlur(value);
  });
  pictureFitSelect.addEventListener('change', () => {
    write('home_picture_fit', pictureFitSelect.value);
    setHomePictureFit(pictureFitSelect.value);
  });

  customHome.addEventListener('change', () => {
    write('home_custom', String(customHome.checked));
    updateHomeRows();
    window.dispatchEvent(new CustomEvent('custom-home-changed'));
  });
  document.getElementById('btn-look-home-folder').addEventListener('click', () => {
    invoke('custom_home_open').catch(error => toast(`${t('Не удалось открыть папку')}: ${error}`, 'error'));
  });

  motion.addEventListener('change', () => {
    write('skin_motion', motion.value);
    window.dispatchEvent(new CustomEvent('skin-motion-changed'));
  });
  showSkin.addEventListener('change', () => {
    write('home_show_skin', String(showSkin.checked));
    showHome();
  });
  showStats.addEventListener('change', () => {
    write('home_show_stats', String(showStats.checked));
    showHome();
  });

  async function restore(settings) {
    for (const key of LOOK_KEYS) {
      if (settings[key] == null) localStorage.removeItem(key);
      else localStorage.setItem(key, settings[key]);
    }
    await applyFont(await invoke('read_custom_font'));
    hasPicture = await loadPicture();
    const colors = storedColors();
    if (colors) applyColors(colors);
    else for (const name of VARIABLES) document.documentElement.style.removeProperty(name);
    showHome();
    syncFields();
    refreshEffects();
    for (const event of ['palette-changed', 'skin-motion-changed', 'custom-home-changed']) {
      window.dispatchEvent(new CustomEvent(event));
    }
  }

  initLibrary({
    capture: () => Object.fromEntries(LOOK_KEYS.map(key => [key, read(key)])),
    ready: Promise.all([fontReady, pictureReady]),
    uploading: () => fontPick.disabled || picturePick.disabled,
    apply: restore,
  });

  document.getElementById('btn-look').addEventListener('click', () => {
    refreshEffects();
    syncFields();
    page.classList.remove('hidden');
    page.querySelector('.page-scroll').scrollTop = 0;
  });
  const close = () => page.classList.add('hidden');
  document.getElementById('modal-look-close').addEventListener('click', close);
  page.addEventListener('click', event => { if (event.target === page) close(); });
  fontReady.then(updateFontStatus);
  pictureReady.then(updatePictureStatus);
  syncFields();
}
