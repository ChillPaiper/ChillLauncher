import { setHTML, setText, setAttr, setLanguage, getLanguage } from './i18n.js';
import { toast } from './toast.js';
import { showConfirm } from './confirm.js';
import { renderVersionOptions, refreshInstalledVersions, getInstalledMap } from './versions.js';

import { beginThemeSettings, discardThemeSettings, prepareThemeSettings, commitThemeSettings, unlockThemeSettings } from './themes.js';
import { applyDownloadProxy, readProxySettings, renderDownloadProxyNote, DEFAULT_WISP } from './download-proxy.js';
import { initVersions } from './versions.js';
import { setRam, getRam } from './ram.js';

const { invoke } = window.__TAURI__.core;

function escHtml(str) {
  if (typeof str !== 'string') return '';
  return str
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function formatBytes(bytes) {
  if (!bytes || bytes <= 0) return '0 МБ';
  const k = 1024;
  const sizes = ['Б', 'КБ', 'МБ', 'ГБ'];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return parseFloat((bytes / Math.pow(k, i)).toFixed(1)) + ' ' + sizes[i];
}

async function loadInstalledVersionsManager() {
  const container = document.getElementById('installed-versions-list');
  const totalSizeEl = document.getElementById('installed-total-size');
  if (!container) return;

  const gameDirInput = document.getElementById('game-dir-input');
  const gameDir = localStorage.getItem('game_dir') || await invoke('get_game_dir');
  if (!gameDir) return;

  try {
    const instMap = getInstalledMap() || {};
    const versionIds = Object.keys(instMap).filter(id => instMap[id]?.installed);

    let sizes = {};
    try {
      sizes = await invoke('get_installed_version_sizes', { gameDir }) || {};
    } catch (e) {
      console.warn('Failed to get version sizes:', e);
    }

    if (versionIds.length === 0) {
      setHTML(container, '<div class="installed-empty-msg">Нет установленных версий на диске</div>');
      if (totalSizeEl) setText(totalSizeEl, '0 МБ');
      return;
    }

    let totalBytes = 0;
    versionIds.forEach(id => {
      totalBytes += (sizes[id] || 0);
    });
    if (totalSizeEl) setText(totalSizeEl, formatBytes(totalBytes));

    setHTML(container, '');
    versionIds.forEach(verId => {
      const info = instMap[verId] || {};
      const sizeBytes = sizes[verId] || 0;

      const item = document.createElement('div');
      item.className = 'installed-version-item';

      const left = document.createElement('div');
      left.className = 'installed-version-left';

      const name = document.createElement('span');
      name.className = 'installed-version-name';
      setText(name, verId);
      left.appendChild(name);

      if (info.vanilla) {
        const tag = document.createElement('span');
        tag.className = 'installed-loader-tag';
        setText(tag, 'Vanilla');
        left.appendChild(tag);
      }
      if (info.fabric) {
        const tag = document.createElement('span');
        tag.className = 'installed-loader-tag tag-fabric';
        setText(tag, 'Fabric');
        left.appendChild(tag);
      }
      if (info.forge) {
        const tag = document.createElement('span');
        tag.className = 'installed-loader-tag tag-forge';
        setText(tag, 'Forge');
        left.appendChild(tag);
      }
      if (info.neoforge) {
        const tag = document.createElement('span');
        tag.className = 'installed-loader-tag tag-neoforge';
        setText(tag, 'NeoForge');
        left.appendChild(tag);
      }
      if (info.forgeoptifine) {
        const tag = document.createElement('span');
        tag.className = 'installed-loader-tag tag-optifine';
        setText(tag, 'ForgeOptiFine');
        left.appendChild(tag);
      }
      if (info.optifine) {
        const tag = document.createElement('span');
        tag.className = 'installed-loader-tag tag-optifine';
        setText(tag, 'OptiFine');
        left.appendChild(tag);
      }

      const right = document.createElement('div');
      right.className = 'installed-version-right';

      const sizeSpan = document.createElement('span');
      sizeSpan.className = 'installed-version-size';
      setText(sizeSpan, formatBytes(sizeBytes));
      right.appendChild(sizeSpan);

      const delBtn = document.createElement('button');
      delBtn.className = 'btn-delete-version';
      setText(delBtn, 'Удалить');
      setAttr(delBtn, 'title', `Удалить версию ${verId}`);
      delBtn.addEventListener('click', async () => {
        const ok = await showConfirm({
          title: 'Удаление версии',
          message: `Удалить версию <b data-i18n-ignore>${escHtml(verId)}</b> и освободить <b>${formatBytes(sizeBytes)}</b> места на диске?`,
          confirmText: 'Удалить',
          cancelText: 'Отмена',
          danger: true,
        });
        if (!ok) return;
        delBtn.disabled = true;
        setText(delBtn, 'Удаление...');
        try {
          await invoke('delete_installed_version', { gameDir, versionId: verId });
          toast(`Версия ${verId} успешно удалена`, 'success');
          await refreshInstalledVersions();
          await loadInstalledVersionsManager();
        } catch (err) {
          toast(`Ошибка при удалении версии: ${err}`, 'error');
          delBtn.disabled = false;
          setText(delBtn, 'Удалить');
        }
      });
      right.appendChild(delBtn);

      item.appendChild(left);
      item.appendChild(right);
      container.appendChild(item);
    });
  } catch (err) {
    console.error('Failed to load installed versions manager:', err);
    container.replaceChildren();
    const message = document.createElement('div');
    message.className = 'installed-empty-msg';
    setText(message, `Ошибка загрузки: ${String(err)}`);
    container.appendChild(message);
  }
}

export function initSettings() {
  const modal = document.getElementById('modal-settings');
  const save = document.getElementById('btn-settings-save');
  const input = id => document.getElementById(id);
  const bar = document.getElementById('settings-save-bar');
  let saving = false;
  // The save bar shows only while the form differs from what was last restored or saved.
  const fields = () => [...modal.querySelectorAll('input, select, textarea')].filter(el => !el.closest('.custom-select-menu, .ram'));
  const snapshot = () => JSON.stringify([getRam(), ...fields().map(el => el.type === 'checkbox' ? el.checked : el.value)]);
  let clean = '';
  const syncBar = () => bar.classList.toggle('is-visible', saving || snapshot() !== clean);
  for (const type of ['input', 'change', 'ram-change']) modal.addEventListener(type, syncBar);
  const restore = (animate = false) => {
    input('language-select').value = getLanguage();
    const proxy = readProxySettings();
    input('toggle-gust-proxy').checked = proxy.enabled;
    input('gust-proxy-endpoint').value = proxy.endpoint;
    input('game-dir-input').value = localStorage.getItem('game_dir') || '';
    input('game-dir-input').classList.remove('input-error');
    input('game-dir-input').setAttribute('aria-invalid', 'false');
    setRam(localStorage.getItem('ram_mb') || '2048', animate);
    input('extra-jvm-args').value = localStorage.getItem('extra_jvm_args') || '';
    input('quick-server-input').value = localStorage.getItem('quick_server') || '';
    input('toggle-snapshots').checked = localStorage.getItem('show_snapshots') === 'true';
    input('toggle-mod-isolation').checked = localStorage.getItem('isolate_mods') !== 'false';
    input('toggle-launcher-updates').checked = localStorage.getItem('chill_update_notices') !== 'false';
    input('launcher-behavior').value = ['hide_restore', 'hide_exit', 'keep'].includes(localStorage.getItem('launcher_behavior'))
      ? localStorage.getItem('launcher_behavior') : 'hide_restore';
    renderDownloadProxyNote();
    window.dispatchEvent(new CustomEvent('settings-form-restored'));
    clean = snapshot();
    syncBar();
  };
  restore();
  document.getElementById('btn-settings').addEventListener('click', async () => {
    if (saving) return;
    restore();
    beginThemeSettings();
    modal.classList.remove('hidden');
    modal.querySelector('.settings-content-scroll').scrollTop = 0;
    await refreshInstalledVersions();
    await loadInstalledVersionsManager();
  });
  const close = () => {
    if (saving) return;
    discardThemeSettings();
    restore();
    modal.classList.add('hidden');
  };
  document.getElementById('modal-settings-close').addEventListener('click', close);
  document.getElementById('btn-settings-reset').addEventListener('click', () => {
    if (saving) return;
    discardThemeSettings();
    restore(true);
    beginThemeSettings();
  });
  modal.addEventListener('click', event => { if (event.target === modal) close(); });
  save.addEventListener('click', async () => {
    if (saving) return;
    const gameDir = input('game-dir-input').value.trim();
    if (!gameDir) {
      toast('Укажите папку с игрой', 'error');
      input('game-dir-input').classList.add('input-error');
      input('game-dir-input').focus();
      return;
    }
    // Capture all values before awaits, so they form one consistent save.
    const values = {
      game_dir: gameDir,
      ram_mb: String(getRam()),
      extra_jvm_args: input('extra-jvm-args').value.trim(),
      quick_server: input('quick-server-input').value.trim(),
      show_snapshots: String(input('toggle-snapshots').checked),
      isolate_mods: String(input('toggle-mod-isolation').checked),
      chill_update_notices: String(input('toggle-launcher-updates').checked),
      launcher_behavior: input('launcher-behavior').value,
      chill_gust_proxy: String(input('toggle-gust-proxy').checked),
      chill_gust_endpoint: input('gust-proxy-endpoint').value.trim() || DEFAULT_WISP,
    };
    const language = input('language-select').value;
    const previousProxy = readProxySettings();
    const sourceChanged = values.chill_gust_proxy !== String(previousProxy.enabled) || values.chill_gust_endpoint !== previousProxy.endpoint;
    saving = true;
    // Freeze the draft while theme/source validation is in progress.
    const controls = [...modal.querySelectorAll('button, input, select')];
    const disabled = controls.map(el => el.disabled);
    controls.forEach(el => { el.disabled = true; });
    setText(save, 'Сохранение...');
    try {
      const prepared = await prepareThemeSettings();
      await invoke('validate_game_directory', { gameDir });
      await invoke('remember_game_directory', { gameDir });
      if (sourceChanged) await applyDownloadProxy({ enabled: values.chill_gust_proxy === 'true', endpoint: values.chill_gust_endpoint });
      for (const [key, value] of Object.entries(values)) localStorage.setItem(key, value);
      clean = snapshot();
      await commitThemeSettings(prepared);
      setLanguage(language);
      renderVersionOptions();
      modal.classList.add('hidden');
      window.dispatchEvent(new CustomEvent('settings-saved'));
      toast('Настройки сохранены', 'success');
      if (sourceChanged) void initVersions();
      else void refreshInstalledVersions();
    } catch (error) {
      unlockThemeSettings();
      toast(`Не удалось сохранить настройки: ${error}`, 'error');
    } finally {
      saving = false;
      controls.forEach((el, i) => { el.disabled = disabled[i]; });
      setText(save, 'Сохранить настройки');
      syncBar();
    }
  });
}
