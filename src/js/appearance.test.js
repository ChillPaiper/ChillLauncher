import test from 'node:test';
import assert from 'node:assert/strict';

// appearance.js reads the Tauri bridge and localStorage when it loads; the pure rules need neither.
globalThis.window = { __TAURI__: { core: { invoke: async () => null } } };
globalThis.localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
const { contrast, checkColors, DEFAULT_COLORS } = await import('./appearance.js');

test('contrast follows the WCAG ratio: black on white is 21, equal colors are 1', () => {
  assert.equal(Math.round(contrast('#000000', '#ffffff')), 21);
  assert.equal(contrast('#4593ff', '#4593ff'), 1);
});

test('the shipped palette passes every readability rule', () => {
  assert.deepEqual(checkColors(DEFAULT_COLORS), []);
});

test('dark text on a dark background is refused, and names the broken pair', () => {
  const broken = checkColors({ ...DEFAULT_COLORS, text: '#202020' });
  assert.ok(broken.some(rule => rule.text === 'text' && rule.on === 'bg'));
});

test('a background close to the text color is refused as well', () => {
  const broken = checkColors({ ...DEFAULT_COLORS, bg: '#f0f0f0' });
  assert.ok(broken.length > 0);
});

test('a dim accent on the background is refused below 3:1', () => {
  const broken = checkColors({ ...DEFAULT_COLORS, accent: '#1a1a2e' });
  assert.ok(broken.some(rule => rule.text === 'accent'));
});
