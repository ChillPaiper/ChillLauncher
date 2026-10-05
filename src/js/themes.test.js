import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

let invokeImpl = async () => [];
globalThis.setInterval = () => 0; // Browser refresh timers do not keep Node tests alive.
const properties = new Map();
const storage = new Map();
const hero = { src: '' };
const heroClasses = new Set();
const heroWrap = {
  offsetWidth: 400,
  classList: {
    add: value => heroClasses.add(value),
    remove: value => heroClasses.delete(value),
  },
};
const autumnArt = 'data:image/png;base64,AAAA';
globalThis.window = {
  __TAURI__: { core: { invoke: (...args) => invokeImpl(...args) } },
};
globalThis.document = {
  addEventListener: () => {},
  documentElement: {
    dataset: {},
    style: {
      setProperty: (key, value) => properties.set(key, value),
      removeProperty: key => properties.delete(key),
      getPropertyValue: key => properties.get(key) || '',
    },
  },
  getElementById: id => id === 'hero-art' ? hero : id === 'hero-art-wrap' ? heroWrap : null,
};
globalThis.localStorage = {
  getItem: key => storage.get(key) || null,
  setItem: (key, value) => storage.set(key, String(value)),
};

const { applyTheme, getActiveTheme, initThemes } = await import('./themes.js');
const autumn = JSON.parse(await readFile(new URL('../../download-site-beta/themes/v1/autumn.json', import.meta.url)));

test('a downloaded theme survives restart and can be switched back to classic', async () => {
  storage.set('chill_theme', 'autumn');
  invokeImpl = async (command, args) => {
    if (command === 'list_theme_cache') return ['autumn'];
    if (command === 'read_theme' && args.id === 'autumn') return autumn;
    if (command === 'read_theme_art' && args.id === 'autumn') return autumnArt;
    if (command === 'refresh_theme') return false;
    throw new Error(`unexpected command: ${command}`);
  };
  await initThemes();
  assert.equal(getActiveTheme().id, 'autumn');
  assert.equal(document.documentElement.dataset.theme, 'autumn');
  assert.equal(document.documentElement.style.getPropertyValue('--theme-accent'), autumn.palette.accent);
  assert.equal(hero.src, autumnArt);
  assert.ok(heroClasses.has('theme-art-enter'));

  applyTheme();
  assert.equal(getActiveTheme().id, 'classic');
  assert.equal(document.documentElement.dataset.theme, undefined);
  assert.equal(document.documentElement.style.getPropertyValue('--theme-accent'), '');
  assert.equal(hero.src, 'assets/hero-island-v130.png');
});

test('a saved JSON-only seasonal theme downloads its artwork in the background', async () => {
  storage.set('chill_theme', 'autumn');
  const commands = [];
  invokeImpl = async (command, args) => {
    commands.push(command);
    if (command === 'list_theme_cache') return [];
    if (command === 'read_theme' && args.id === 'autumn') return autumn;
    if (command === 'download_theme' && args.id === 'autumn') return autumn;
    if (command === 'read_theme_art' && args.id === 'autumn') return autumnArt;
    throw new Error(`unexpected command: ${command}`);
  };
  await initThemes();
  await new Promise(setImmediate);
  assert.ok(commands.includes('download_theme'));
  assert.equal(getActiveTheme().id, 'autumn');
  assert.equal(storage.get('chill_theme'), 'autumn');
  assert.equal(hero.src, autumnArt);
});

test('missing saved theme falls back to classic without fetching the server', async () => {
  storage.set('chill_theme', 'winter');
  invokeImpl = async command => {
    assert.equal(command, 'list_theme_cache');
    return [];
  };
  await initThemes();
  assert.equal(getActiveTheme().id, 'classic');
  assert.equal(storage.get('chill_theme'), 'classic');
});

test('an invalid palette is rejected before changing the active theme', () => {
  applyTheme(autumn);
  assert.throws(() => applyTheme({ ...autumn, palette: { ...autumn.palette, accent: 'url(https://example.com)' } }));
  assert.equal(getActiveTheme().id, 'autumn');
  assert.equal(document.documentElement.style.getPropertyValue('--theme-accent'), autumn.palette.accent);
});

test('the End theme restores cached artwork and its palette after restart', async () => {
  const end = JSON.parse(await readFile(new URL('../../download-site-beta/themes/v2/end.json', import.meta.url)));
  storage.set('chill_theme', 'end');
  invokeImpl = async (command, args) => {
    if (command === 'list_theme_cache') return ['end'];
    if (command === 'read_theme' && args.id === 'end') return end;
    if (command === 'read_theme_art' && args.id === 'end') return autumnArt;
    if (command === 'refresh_theme') return false;
    throw new Error(`unexpected command: ${command}`);
  };
  await initThemes();
  assert.equal(getActiveTheme().id, 'end');
  assert.equal(document.documentElement.dataset.theme, 'end');
  assert.equal(properties.get('--color-primary'), end.palette.accent);
  assert.equal(hero.src, autumnArt);
  applyTheme();
});
