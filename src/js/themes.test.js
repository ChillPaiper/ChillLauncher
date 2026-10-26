import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

let invokeImpl = async () => [];
globalThis.setInterval = () => 0; // Browser refresh timers do not keep Node tests alive.
const properties = new Map();
const storage = new Map();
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
  getElementById: () => null,
};
globalThis.localStorage = {
  getItem: key => storage.get(key) || null,
  setItem: (key, value) => storage.set(key, String(value)),
};

const { applyTheme, getActiveTheme, initThemes, SEASONAL_THEMES_AVAILABLE } = await import('./themes.js');
const autumn = JSON.parse(await readFile(new URL('../../download-site-beta/themes/v1/autumn.json', import.meta.url)));

test('while seasonal themes are paused, a saved one is kept but Classic is shown', async () => {
  assert.equal(SEASONAL_THEMES_AVAILABLE, false);
  storage.set('chill_theme', 'autumn');
  const commands = [];
  invokeImpl = async command => { commands.push(command); return []; };
  await initThemes();
  assert.equal(getActiveTheme().id, 'classic');
  assert.equal(document.documentElement.dataset.theme, undefined);
  assert.equal(storage.get('chill_theme'), 'autumn');
  assert.deepEqual(commands, []);
});

test('a theme palette applies and Classic clears it again', () => {
  applyTheme(autumn);
  assert.equal(getActiveTheme().id, 'autumn');
  assert.equal(document.documentElement.dataset.theme, 'autumn');
  assert.equal(document.documentElement.style.getPropertyValue('--accent'), autumn.palette.accent);
  applyTheme();
  assert.equal(getActiveTheme().id, 'classic');
  assert.equal(document.documentElement.dataset.theme, undefined);
  assert.equal(document.documentElement.style.getPropertyValue('--accent'), '');
});

test('an invalid palette is rejected before changing the active theme', () => {
  applyTheme(autumn);
  assert.throws(() => applyTheme({ ...autumn, palette: { ...autumn.palette, accent: 'url(https://example.com)' } }));
  assert.equal(getActiveTheme().id, 'autumn');
  assert.equal(document.documentElement.style.getPropertyValue('--accent'), autumn.palette.accent);
  applyTheme();
});

test('the published End theme passes palette validation', async () => {
  const end = JSON.parse(await readFile(new URL('../../download-site-beta/themes/v2/end.json', import.meta.url)));
  applyTheme(end);
  assert.equal(properties.get('--accent'), end.palette.accent);
  applyTheme();
});
