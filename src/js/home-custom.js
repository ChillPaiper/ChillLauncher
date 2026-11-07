// Свой главный экран: appearance/home/index.html from the launcher's data folder (custom_home.rs),
// shown over the home stage in place of the title and the right column.
//
// The frame is sandboxed with scripts only, so the page has its own opaque origin: it cannot
// touch this document, the launcher's commands or the network (its CSP comes from
// custom_home.rs). It gets everything as one 'chill:state' message, whose format is described in
// the template (src-tauri/home-template/index.html): when it loads, when it asks with
// 'chill:ready' and whenever something it shows changes. Nothing secret goes there: no tokens,
// account ids or paths.

import { getActiveAccount } from './accounts.js';
import { getActiveBuild, getBuilds } from './builds.js';
import { loadStats } from './home.js';
import { getLanguage, t } from './i18n.js';
import { getSelectedVersion } from './versions.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const stage = document.getElementById('main-banner');
const COLORS = {
  bg: '--bg', panel: '--panel', text: '--text', muted: '--muted', faint: '--faint', line: '--line',
  accent: '--accent', accentLight: '--accent-light', accentInk: '--accent-ink',
};

let frame = null;
let stamp = null;
let skin = { image: null, model: 'classic', url: null };
let stats = null;
let visible = true;
let queued = false;

const read = key => { try { return localStorage.getItem(key); } catch { return null; } };
export const isCustomHomeOn = () => read('home_custom') === 'true';

// The scheme's address differs by engine: WebView2 maps custom schemes to http://<scheme>.localhost.
function origin() {
  return document.documentElement.dataset.platform === 'windows' ? 'http://chillhome.localhost' : 'chillhome://localhost';
}

function skinUrl() {
  const image = skin.image;
  if (!image?.naturalWidth) return null;
  if (skin.url) return skin.url;
  if (image.src.startsWith('data:image/png')) {
    skin.url = image.src;
  } else {
    const canvas = document.createElement('canvas');
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    canvas.getContext('2d').drawImage(image, 0, 0);
    skin.url = canvas.toDataURL('image/png');
  }
  return skin.url;
}

function state() {
  const account = getActiveAccount();
  const css = getComputedStyle(document.documentElement);
  const last = stats?.last;
  const build = getActiveBuild();
  return {
    type: 'chill:state',
    version: 1,
    language: getLanguage(),
    visible,
    player: account ? {
      name: account.username || '',
      kind: account.type || 'offline',
      model: skin.model === 'slim' ? 'slim' : 'classic',
      skin: skinUrl(),
    } : null,
    game: {
      version: getSelectedVersion()?.id || null,
      loader: document.getElementById('loader-select')?.value || 'vanilla',
      build: build?.name || null,
    },
    stats: {
      totalSeconds: stats?.total || 0,
      weeks: stats?.weeks ? [...stats.weeks] : Array(12).fill(0),
      firstPlayed: stats?.first || null,
      lastGame: last ? {
        version: last.version || null,
        loader: last.loader || null,
        build: (last.build && getBuilds().find(b => b.id === last.build)?.name) || null,
        start: last.start,
        end: last.end || null,
      } : null,
      versions: stats?.versions || 0,
      builds: stats?.builds || 0,
      diskBytes: stats?.disk || 0,
    },
    colors: Object.fromEntries(Object.entries(COLORS).map(([key, name]) => [key, css.getPropertyValue(name).trim()])),
  };
}

// Sends the state once for any number of changes in the same task.
function send() {
  if (!frame || queued) return;
  queued = true;
  queueMicrotask(() => {
    queued = false;
    frame?.contentWindow?.postMessage(state(), '*');
  });
}

async function refreshStats() {
  if (!frame) return;
  try {
    stats = await loadStats();
  } catch (error) {
    console.warn('Home statistics are unavailable:', error);
  }
  send();
}

// Shows the page, or reloads it when its folder changed since it was loaded.
async function load() {
  if (!isCustomHomeOn()) return;
  let next = await invoke('custom_home_stamp');
  if (next === null) {
    await invoke('custom_home_prepare');
    next = await invoke('custom_home_stamp');
  }
  if (!isCustomHomeOn()) return;
  if (!frame) {
    frame = document.createElement('iframe');
    frame.className = 'home-custom';
    frame.title = t('Свой главный экран');
    frame.setAttribute('sandbox', 'allow-scripts');
    frame.setAttribute('referrerpolicy', 'no-referrer');
    frame.addEventListener('load', send);
    stage.append(frame);
    stage.classList.add('is-custom');
    frame.style.visibility = visible ? '' : 'hidden';
    refreshStats();
  } else if (next === stamp) {
    return;
  }
  stamp = next;
  frame.src = `${origin()}/index.html?v=${next}`;
}

function unload() {
  frame?.remove();
  frame = null;
  stamp = null;
  stage.classList.remove('is-custom');
}

async function apply() {
  if (!isCustomHomeOn()) { unload(); return; }
  try {
    await load();
  } catch (error) {
    console.warn('The custom home page is unavailable:', error);
    unload();
  }
}

// Pages lie over home; while one is open the frame is hidden, so the engine stops drawing it.
function watchPages() {
  const pages = [...document.querySelectorAll('.modal-overlay.page')];
  const update = () => {
    const next = !pages.some(page => !page.classList.contains('hidden'));
    if (next === visible) return;
    visible = next;
    if (!frame) return;
    frame.style.visibility = visible ? '' : 'hidden';
    if (visible) refreshStats();
    else send();
  };
  const observer = new MutationObserver(update);
  for (const page of pages) observer.observe(page, { attributes: true, attributeFilter: ['class'] });
  update();
}

export function initCustomHome() {
  if (!stage) return;
  window.addEventListener('message', event => {
    if (!frame || event.source !== frame.contentWindow) return;
    if (event.data?.type === 'chill:ready') send();
  });
  window.addEventListener('chill-skin', event => {
    skin = { image: event.detail?.image || null, model: event.detail?.model, url: null };
    send();
  });
  for (const name of ['account-changed', 'language-changed', 'palette-changed', 'launch-target-changed', 'build-changed']) {
    window.addEventListener(name, send);
  }
  window.addEventListener('custom-home-changed', apply);
  // Editing the file happens in another window; coming back reloads the page if it changed.
  window.addEventListener('focus', () => { if (frame) apply(); });
  listen('game-exit', () => refreshStats()).catch(() => {});
  watchPages();
  apply();
}
