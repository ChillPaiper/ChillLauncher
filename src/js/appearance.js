// Appearance: the colors, font and home picture chosen on the Оформление page.
//
// For coders: DEFAULT_COLORS is the palette the launcher ships with. The page sets only the four
// colors below; the rest of the palette is derived from them in applyColors(). A color that would
// make the text hard to read is refused, so no combination can leave the launcher unreadable.

import { t } from './i18n.js';
import { toast } from './toast.js';

const { invoke } = window.__TAURI__.core;

export const DEFAULT_COLORS = { bg: '#0f1011', panel: '#161719', text: '#f7f8f8', accent: '#4593ff' };
const COLOR_KEYS = ['bg', 'panel', 'text', 'accent'];
// Palette variables this module sets; removing them returns the stylesheet's own values.
const VARIABLES = ['--bg', '--frame', '--rail', '--panel', '--panel-2', '--text', '--accent',
  '--accent-light', '--accent-deep', '--accent-ink', '--glow'];
// The launcher's secondary text color, which the rules compare against as it is.
const MUTED = '#8a8f98';
const FONT_LIMIT = 3 * 1024 * 1024;

// The pairs that must stay readable, with the lowest contrast ratio each may have.
const RULES = [
  { text: 'text', on: 'bg', min: 4.5 },
  { text: 'text', on: 'panel', min: 4.5 },
  { text: MUTED, on: 'bg', min: 3 },
  { text: 'accent', on: 'bg', min: 3 },
];

let baseFont = '';
let customFont = false;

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

// Returns the rules a palette breaks; an empty list means the text stays readable.
export function checkColors(colors) {
  const value = name => (name === 'text' || name === 'accent' ? colors[name] : name);
  return RULES.filter(rule => contrast(value(rule.text), colors[rule.on]) < rule.min);
}

// Sets the palette as CSS variables; everything else is derived from these, as in base.css.
export function applyColors(colors) {
  const style = document.documentElement.style;
  const ink = contrast(colors.accent, '#04101f') >= contrast(colors.accent, '#ffffff') ? '#04101f' : '#ffffff';
  style.setProperty('--bg', colors.bg);
  style.setProperty('--frame', mix(colors.bg, '#000000', 0.25));
  style.setProperty('--rail', mix(colors.bg, '#000000', 0.25));
  style.setProperty('--panel', colors.panel);
  style.setProperty('--panel-2', mix(colors.panel, '#ffffff', 0.04));
  style.setProperty('--text', colors.text);
  style.setProperty('--accent', colors.accent);
  style.setProperty('--accent-light', mix(colors.accent, '#ffffff', 0.45));
  style.setProperty('--accent-deep', mix(colors.accent, '#000000', 0.25));
  style.setProperty('--accent-ink', ink);
  style.setProperty('--glow', mix(colors.accent, '#000000', 0.6));
}

function storedColors() {
  try {
    const saved = JSON.parse(read('appearance_colors') || 'null');
    if (!saved || COLOR_KEYS.some(key => !/^#[0-9a-f]{6}$/i.test(saved[key] || ''))) return null;
    return Object.fromEntries(COLOR_KEYS.map(key => [key, saved[key].toLowerCase()]));
  } catch {
    return null;
  }
}

// Loads the font the user chose (kept by the launcher) under the name ChillCustom, or drops it.
async function applyFont(font) {
  const root = document.documentElement;
  if (!baseFont) baseFont = getComputedStyle(root).getPropertyValue('--font-ui').trim();
  if (!font) {
    root.style.removeProperty('--font-ui');
    customFont = false;
    return;
  }
  try {
    const face = new FontFace('ChillCustom', `url(data:application/octet-stream;base64,${font.data}) format('${font.format}')`);
    await face.load();
    document.fonts.add(face);
    root.style.setProperty('--font-ui', `'ChillCustom', ${baseFont}`);
    customFont = true;
  } catch (error) {
    console.warn('Custom font could not be loaded:', error);
    customFont = false;
  }
}

// The home picture's parts: the character and the play numbers (the file is home-skin.js).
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
  invoke('read_custom_font')
    .then(font => applyFont(font))
    .catch(error => console.warn('Custom font is unavailable:', error));

  const page = document.getElementById('modal-look');
  if (!page) return;
  const fields = Object.fromEntries(COLOR_KEYS.map(key => [key, document.getElementById(`look-${key}`)]));
  const status = document.getElementById('look-status');
  const fontStatus = document.getElementById('look-font-status');
  const fontInput = document.getElementById('look-font-input');
  const motion = document.getElementById('look-motion');
  const showSkin = document.getElementById('look-show-skin');
  const showStats = document.getElementById('look-show-stats');

  const showStatus = message => { if (status) status.textContent = message; };
  const updateFontStatus = () => {
    if (fontStatus) fontStatus.textContent = customFont ? (read('appearance_font_name') || t('Свой шрифт')) : 'Tektur';
  };
  const syncFields = () => {
    const current = storedColors() || DEFAULT_COLORS;
    for (const key of COLOR_KEYS) if (fields[key]) fields[key].value = current[key];
    updateFontStatus();
    if (motion) motion.value = read('skin_motion') || '15';
    if (showSkin) showSkin.checked = read('home_show_skin') !== 'false';
    if (showStats) showStats.checked = read('home_show_stats') !== 'false';
  };

  for (const key of COLOR_KEYS) {
    fields[key]?.addEventListener('input', () => {
      const current = storedColors() || { ...DEFAULT_COLORS };
      const candidate = { ...current, [key]: fields[key].value };
      if (checkColors(candidate).length) {
        fields[key].value = current[key];
        showStatus(t('Этот цвет делает текст плохо читаемым, поэтому не применён.'));
        return;
      }
      write('appearance_colors', JSON.stringify(candidate));
      applyColors(candidate);
      showStatus('');
    });
  }

  document.getElementById('btn-look-colors-reset')?.addEventListener('click', () => {
    write('appearance_colors', null);
    for (const name of VARIABLES) document.documentElement.style.removeProperty(name);
    syncFields();
    showStatus('');
  });

  document.getElementById('btn-look-font')?.addEventListener('click', () => fontInput?.click());
  fontInput?.addEventListener('change', async () => {
    const file = fontInput.files?.[0];
    fontInput.value = '';
    if (!file) return;
    if (file.size > FONT_LIMIT) {
      showStatus(t('Шрифт больше 3 МБ.'));
      return;
    }
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      let binary = '';
      for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
      await invoke('save_custom_font', { data: btoa(binary) });
      write('appearance_font_name', file.name);
      await applyFont(await invoke('read_custom_font'));
      updateFontStatus();
      showStatus('');
    } catch (error) {
      toast(`${t('Не удалось загрузить шрифт')}: ${error}`, 'error');
    }
  });
  document.getElementById('btn-look-font-reset')?.addEventListener('click', async () => {
    try {
      await invoke('remove_custom_font');
      write('appearance_font_name', null);
      await applyFont(null);
      updateFontStatus();
    } catch (error) {
      toast(`${t('Не удалось вернуть шрифт')}: ${error}`, 'error');
    }
  });

  motion?.addEventListener('change', () => {
    write('skin_motion', motion.value);
    window.dispatchEvent(new CustomEvent('skin-motion-changed'));
  });
  showSkin?.addEventListener('change', () => {
    write('home_show_skin', String(showSkin.checked));
    showHome();
  });
  showStats?.addEventListener('change', () => {
    write('home_show_stats', String(showStats.checked));
    showHome();
  });

  document.getElementById('btn-look')?.addEventListener('click', () => {
    syncFields();
    page.classList.remove('hidden');
  });
  document.getElementById('modal-look-close')?.addEventListener('click', () => page.classList.add('hidden'));
  page.addEventListener('click', event => { if (event.target === page) page.classList.add('hidden'); });
}
