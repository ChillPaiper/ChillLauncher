import test from 'node:test';
import assert from 'node:assert/strict';

// appearance.js reads the Tauri bridge and localStorage when it loads; the pure helpers need neither.
globalThis.window = { __TAURI__: { core: { invoke: async () => null } } };
globalThis.localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
const { contrast, inkFor, normalizeHex } = await import('./appearance.js');

test('contrast follows the WCAG ratio: black on white is 21, equal colors are 1', () => {
  assert.equal(Math.round(contrast('#000000', '#ffffff')), 21);
  assert.equal(contrast('#4593ff', '#4593ff'), 1);
});

test('button text is the dark ink on a light accent and white on a dark one', () => {
  assert.equal(inkFor('#4593ff'), '#04101f');
  assert.equal(inkFor('#ffd06f'), '#04101f');
  assert.equal(inkFor('#3a1d6e'), '#ffffff');
});

test('typed HEX values are accepted with or without # and in any case', () => {
  assert.equal(normalizeHex('#4593FF'), '#4593ff');
  assert.equal(normalizeHex(' 4593ff '), '#4593ff');
  assert.equal(normalizeHex('#4593f'), null);
  assert.equal(normalizeHex('red'), null);
  assert.equal(normalizeHex('#4593ffaa'), null);
});
