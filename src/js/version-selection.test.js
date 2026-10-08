import test from 'node:test';
import assert from 'node:assert/strict';
import { readSelectedLoader, saveSelectedLoader } from './version-selection.js';

function storage(initial = {}) {
  const values = new Map(Object.entries(initial));
  return { getItem: key => values.get(key) ?? null, setItem: (key, value) => values.set(key, value) };
}

test('Forge choice survives reload and separate versions retain separate loaders', () => {
  const saved = storage();
  saveSelectedLoader(saved, '1.16.5', 'forge');
  saveSelectedLoader(saved, '1.21.1', 'fabric');
  assert.equal(readSelectedLoader(saved, '1.16.5'), 'forge');
  assert.equal(readSelectedLoader(saved, '1.21.1'), 'fabric');
  saveSelectedLoader(saved, '1.16.5', 'vanilla');
  assert.equal(readSelectedLoader(saved, '1.16.5'), 'vanilla');
  assert.equal(readSelectedLoader(saved, '1.21.1'), 'fabric');
});

test('invalid storage and loader values cannot corrupt remembered types', () => {
  const saved = storage({ selected_loaders_by_version: 'invalid json' });
  assert.equal(readSelectedLoader(saved, '1.16.5'), 'vanilla');
  saveSelectedLoader(saved, '1.16.5', 'forge');
  saveSelectedLoader(saved, '1.16.5', 'curseforge');
  assert.equal(readSelectedLoader(saved, '1.16.5'), 'forge');
  assert.equal(readSelectedLoader(storage({ selected_loaders_by_version: '[]' }), '1.16.5'), 'vanilla');
});

test('legacy selection is accepted and prototype keys are handled as data', () => {
  const saved = storage({ selected_loader: 'forge' });
  assert.equal(readSelectedLoader(saved, '1.16.5'), 'forge');
  saveSelectedLoader(saved, '__proto__', 'fabric');
  assert.equal(readSelectedLoader(saved, '__proto__'), 'fabric');
});
