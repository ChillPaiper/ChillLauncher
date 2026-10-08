const LOADERS = new Set(['vanilla', 'fabric', 'forge', 'neoforge', 'optifine', 'forgeoptifine']);
const KEY = 'selected_loaders_by_version';

function savedLoaders(storage) {
  try {
    const value = JSON.parse(storage.getItem(KEY) || '{}');
    return value && typeof value === 'object' && !Array.isArray(value) ? value : {};
  } catch { return {}; }
}

export function readSelectedLoader(storage, version) {
  const saved = savedLoaders(storage);
  const loader = Object.hasOwn(saved, version) ? saved[version] : storage.getItem('selected_loader');
  return LOADERS.has(loader) ? loader : 'vanilla';
}

export function saveSelectedLoader(storage, version, loader) {
  if (!version || !LOADERS.has(loader)) return;
  const saved = savedLoaders(storage);
  Object.defineProperty(saved, version, { value: loader, enumerable: true, configurable: true });
  storage.setItem(KEY, JSON.stringify(saved));
  storage.setItem('selected_loader', loader);
}
