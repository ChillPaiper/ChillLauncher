const LABELS = { vanilla: 'Vanilla', fabric: 'Fabric', forge: 'Forge', neoforge: 'NeoForge', optifine: 'OptiFine', forgeoptifine: 'ForgeOptiFine' };
const COMPONENT = /^[A-Za-z0-9][A-Za-z0-9._+\-]{0,126}[A-Za-z0-9]$/;

export function validateLoaderCatalog(value, version) {
  if (!value || value.minecraft !== version || !value.loaders || typeof value.loaders !== 'object' || Array.isArray(value.loaders)) throw new Error('Каталог относится к другой версии');
  const loaders = {};
  for (const [id, data] of Object.entries(value.loaders)) {
    if (!(id in LABELS) || !data || typeof data.version !== 'string' || !COMPONENT.test(data.version) || data.version.includes('..')) continue;
    if (id === 'forgeoptifine' && (typeof data.forge !== 'string' || !COMPONENT.test(data.forge))) continue;
    loaders[id] = { ...data };
  }
  return loaders;
}

export function loaderChoices(catalog, installed = {}) {
  return Object.entries(LABELS)
    .filter(([id]) => id === 'vanilla' || Boolean(catalog?.[id]) || installed[id] === true)
    .map(([id, label]) => ({ id, label: installed[id] ? `${label}  ✓` : label }));
}
