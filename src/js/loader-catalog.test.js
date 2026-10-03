import assert from 'node:assert/strict';
import test from 'node:test';
import { loaderChoices, validateLoaderCatalog } from './loader-catalog.js';

test('unsupported types are absent while installed types stay usable offline', () => {
  assert.deepEqual(loaderChoices({ fabric: { version: '0.18.0' } }).map(x => x.id), ['vanilla', 'fabric']);
  assert.deepEqual(loaderChoices(null, { forge: true }).map(x => x.id), ['vanilla', 'forge']);
});
test('new types appear when the refreshed catalogue publishes them', () => {
  const value = validateLoaderCatalog({ minecraft: '26.3', loaders: { optifine: { version: 'HD_U_J8' }, forgeoptifine: { version: 'HD_U_J8', forge: '66.0.9' } } }, '26.3');
  assert.deepEqual(loaderChoices(value).map(x => x.id), ['vanilla', 'optifine', 'forgeoptifine']);
});
test('rejects another version and ignores invalid or invented loader data', () => {
  assert.throws(() => validateLoaderCatalog({ minecraft: '1.21.1', loaders: {} }, '26.3'));
  const value = validateLoaderCatalog({ minecraft: '26.3', loaders: { optifine: { version: '../bad' }, forgeoptifine: { version: 'HD_U_J8' }, surprise: { version: '1.0' } } }, '26.3');
  assert.deepEqual(value, {});
});
