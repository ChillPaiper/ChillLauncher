// "Моды и ресурсы" → "Сборки": the player's own named builds. A build is a version, a loader
// and a mods folder of its own (`version_mods/build-<id>`), swapped in when the game starts.
// Choosing a build points the launch bar at it; while the bar shows it, the Mods tab and
// the Play button work with that build.

import { setText, setAttr, t } from './i18n.js';
import { toast } from './toast.js';
import { showConfirm } from './confirm.js';
import { getSelectedVersion, getInstalledMap, getVersionCatalog, selectVersionAndLoader } from './versions.js';
import { riseIn } from './motion.js';

const { invoke } = window.__TAURI__.core;

const ACTIVE_KEY = 'active_build';
const LOADER_NAMES = { vanilla: 'Vanilla', fabric: 'Fabric', forge: 'Forge', neoforge: 'NeoForge', optifine: 'OptiFine', forgeoptifine: 'ForgeOptiFine' };

const page = document.getElementById('modal-mods');
const tab = document.getElementById('tab-builds');
const panel = document.getElementById('panel-builds');
const list = document.getElementById('builds-list');
const empty = document.getElementById('builds-empty');
const isolationNote = document.getElementById('builds-isolation-off');
const formFold = document.getElementById('build-form-fold');
const form = document.getElementById('build-form');
const nameInput = document.getElementById('build-name');
const versionInput = document.getElementById('build-version');
const loaderInput = document.getElementById('build-loader');
const saveButton = document.getElementById('build-save');
const launchBuild = document.getElementById('launch-build');
const launchBuildName = document.getElementById('launch-build-name');
const modsNote = document.getElementById('mods-build-note');
const modsNoteText = document.getElementById('mods-build-note-text');

let builds = [];
let editing = null;
let openId = null;
let onPlay = () => {};

const gameDir = () => localStorage.getItem('game_dir') || '';
const isolationOn = () => localStorage.getItem('isolate_mods') !== 'false';
export const buildModsKey = build => `build-${build.id}`;

function plural(n, one, few, many) {
  const m10 = n % 10, m100 = n % 100;
  return m10 === 1 && m100 !== 11 ? one : m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14) ? few : many;
}

/** The chosen build, but only while the launch bar still shows its version and loader. */
export function getActiveBuild() {
  const id = localStorage.getItem(ACTIVE_KEY);
  const build = id && builds.find(b => b.id === id);
  if (!build || !isolationOn()) return null;
  const loader = document.getElementById('loader-select')?.value;
  return getSelectedVersion()?.id === build.version && loader === build.loader ? build : null;
}

export function getBuilds() { return builds; }

function announce() {
  syncLaunchBar();
  window.dispatchEvent(new CustomEvent('build-changed', { detail: getActiveBuild() }));
}

function syncLaunchBar() {
  const build = getActiveBuild();
  launchBuild?.classList.toggle('hidden', !build);
  if (build && launchBuildName) setText(launchBuildName, build.name, false);
  modsNote?.classList.toggle('hidden', !build);
  if (build && modsNoteText) {
    setText(modsNoteText, t('Моды ставятся в сборку «{0}», {1}').replace('{0}', build.name).replace('{1}', `${build.version} ${LOADER_NAMES[build.loader] || build.loader}`), false);
  }
}

function useBuild(build) {
  if (!selectVersionAndLoader(build.version, build.loader)) {
    toast('Версия этой сборки не найдена в списке версий', 'error');
    return false;
  }
  localStorage.setItem(ACTIVE_KEY, build.id);
  announce();
  return true;
}

export function leaveBuild() {
  localStorage.removeItem(ACTIVE_KEY);
  announce();
}

// ── Form: new build or rename ────────────────────────────────
function fillVersionOptions(selected) {
  const installed = getInstalledMap();
  const installedIds = Object.keys(installed).filter(id => installed[id]?.installed);
  const releases = getVersionCatalog().filter(v => v.type === 'release').map(v => v.id);
  const ids = [...new Set([...installedIds, ...releases, selected].filter(Boolean))];
  versionInput.replaceChildren(...ids.map(id => new Option(id, id)));
  versionInput.value = selected && ids.includes(selected) ? selected : (getSelectedVersion()?.id || ids[0] || '');
}

function openForm(build = null) {
  editing = build;
  fillVersionOptions(build?.version);
  // Builds are for mods, so only mod loaders are offered; anything else falls back to Fabric.
  loaderInput.value = build?.loader || document.getElementById('loader-select')?.value || 'fabric';
  if (!loaderInput.value) loaderInput.value = 'fabric';
  nameInput.value = build?.name || '';
  setText(saveButton, build ? 'Сохранить' : 'Создать');
  formFold.classList.add('is-open');
  formFold.removeAttribute('inert');
  setTimeout(() => nameInput.focus(), 60);
}

function closeForm() {
  editing = null;
  formFold.classList.remove('is-open');
  formFold.setAttribute('inert', '');
}

async function submitForm(event) {
  event.preventDefault();
  const input = { id: editing?.id || null, name: nameInput.value, version: versionInput.value, loader: loaderInput.value };
  try {
    const saved = await invoke('save_build', { build: input });
    const wasEditing = !!editing;
    closeForm();
    await reload();
    openId = saved.id;
    render();
    if (!wasEditing) toast(`Сборка «${saved.name}» создана. Теперь добавь в неё моды.`, 'success');
    if (localStorage.getItem(ACTIVE_KEY) === saved.id) useBuild(saved);
  } catch (error) {
    toast(String(error), 'error');
  }
}

// ── List ─────────────────────────────────────────────────────
async function reload() {
  try { builds = await invoke('list_builds'); }
  catch (error) { console.warn('Builds are unavailable:', error); builds = []; }
  setText(document.getElementById('builds-count'), builds.length, false);
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) setText(node, text);
  return node;
}

function button(label, className, action) {
  const node = el('button', `btn btn-sm ${className}`, label);
  node.type = 'button';
  node.addEventListener('click', event => { event.stopPropagation(); action(); });
  return node;
}

async function fillMods(build, row) {
  const box = row.querySelector('.build-mods');
  const count = row.querySelector('.build-count');
  let mods = [];
  try { mods = await invoke('list_mods', { gameDir: gameDir(), subfolder: buildModsKey(build), contentType: 'mods' }) || []; }
  catch (error) { console.warn('Build mods are unavailable:', error); }
  setText(count, mods.length ? `${mods.length} ${plural(mods.length, 'мод', 'мода', 'модов')}` : 'без модов');
  box.replaceChildren(...(mods.length
    ? mods.map(mod => {
      const item = el('span', mod.enabled ? '' : 'is-off');
      setText(item, mod.name || mod.filename, false);
      return item;
    })
    : [el('span', 'is-empty', 'Модов пока нет. Нажми «Добавить моды», и они установятся прямо в эту сборку.')]));
}

function render() {
  const active = getActiveBuild();
  isolationNote.classList.toggle('hidden', isolationOn());
  empty.classList.toggle('hidden', builds.length > 0);
  list.replaceChildren(...[...builds].sort((a, b) => b.created - a.created).map((build, index) => {
    const row = el('div', 'build-row');
    row.style.setProperty('--i', index);
    row.tabIndex = 0;
    row.classList.toggle('is-open', build.id === openId);
    row.classList.toggle('is-active', build.id === active?.id);

    const main = el('div', 'build-main');
    const title = el('div', 'build-title');
    const name = el('b');
    setText(name, build.name, false);
    title.append(name);
    if (build.id === active?.id) title.append(el('span', 'build-badge', 'выбрана внизу'));
    const sub = el('div', 'build-sub');
    const target = el('span');
    setText(target, `${build.version} ${LOADER_NAMES[build.loader] || build.loader}`, false);
    sub.append(target, el('span', 'build-count', ''));
    main.append(title, sub);

    const more = el('div', 'build-more');
    const inner = el('div', 'build-more-inner');
    const actions = el('div', 'build-actions');
    actions.append(
      button('Играть', 'btn-primary', () => { if (useBuild(build)) onPlay(); }),
      button('Добавить моды', 'btn-secondary', () => { if (useBuild(build)) openModsOf(); }),
      button('Изменить', 'btn-ghost', () => openForm(build)),
      button('Папка', 'btn-ghost', () => invoke('open_mods_folder', { gameDir: gameDir(), subfolder: buildModsKey(build), contentType: 'mods' }).catch(error => toast(String(error), 'error'))),
      button('Удалить', 'btn-ghost btn-danger-text', () => removeBuild(build)),
    );
    inner.append(el('div', 'build-mods'), actions);
    more.append(inner);
    row.append(main, more);

    row.addEventListener('click', () => {
      openId = openId === build.id ? null : build.id;
      list.querySelectorAll('.build-row').forEach(other => other.classList.toggle('is-open', other === row && openId === build.id));
    });
    row.addEventListener('keydown', event => {
      if (event.target === row && (event.key === 'Enter' || event.key === ' ')) { event.preventDefault(); row.click(); }
    });
    fillMods(build, row);
    return row;
  }));
}

async function removeBuild(build) {
  const ok = await showConfirm({
    title: 'Удаление сборки',
    message: `Удалить сборку «${build.name}» вместе с её модами? Миры и версии Minecraft останутся.`,
    confirmText: 'Удалить',
    danger: true,
  });
  if (!ok) return;
  try {
    await invoke('delete_build', { gameDir: gameDir(), id: build.id });
    if (localStorage.getItem(ACTIVE_KEY) === build.id) leaveBuild();
    await reload();
    render();
  } catch (error) {
    toast(String(error), 'error');
  }
}

// Leaves the builds tab for the Mods catalog, which now installs into the chosen build.
function openModsOf() {
  document.getElementById('chip-type-mods')?.click();
  document.getElementById('tab-mods-catalog')?.click();
}

// ── Tab switching: the builds tab replaces the whole body of the page ─
// The body that comes in rises into place both ways, so leaving Сборки animates like entering it.
function show(on) {
  const switched = page.classList.contains('is-builds') !== on;
  page.classList.toggle('is-builds', on);
  tab.classList.toggle('active', on);
  tab.setAttribute('aria-selected', String(on));
  panel.classList.toggle('hidden', !on);
  if (on) {
    page.querySelectorAll('.category-chip').forEach(chip => chip.classList.remove('active'));
    render();
  } else {
    closeForm();
  }
  if (!switched) return;
  riseIn(on ? [panel]
    : [...page.querySelectorAll(':scope > .modal-box > :is(.mods-build-note, .mods-toolbar, .server-panel, .mods-panel)')]);
}

export async function initBuilds({ play } = {}) {
  if (!tab || !panel) return;
  onPlay = play || onPlay;
  await reload();
  closeForm();
  tab.addEventListener('click', () => show(true));
  page.querySelectorAll('.category-chip').forEach(chip => chip.addEventListener('click', () => show(false)));
  document.getElementById('btn-build-new')?.addEventListener('click', () => (formFold.classList.contains('is-open') && !editing ? closeForm() : openForm()));
  document.getElementById('build-cancel')?.addEventListener('click', closeForm);
  form.addEventListener('submit', submitForm);
  document.getElementById('launch-build-clear')?.addEventListener('click', leaveBuild);
  document.getElementById('mods-build-leave')?.addEventListener('click', leaveBuild);
  // Picking another version or loader hides the build; picking its pair again shows it.
  let last;
  window.addEventListener('launch-target-changed', () => queueMicrotask(() => {
    const id = getActiveBuild()?.id ?? null;
    if (id !== last) { last = id; announce(); }
  }));
  window.addEventListener('settings-saved', announce);
  setAttr(document.getElementById('launch-build-clear'), 'title', 'Играть без сборки');
  announce();
}
