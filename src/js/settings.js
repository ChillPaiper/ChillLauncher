import { setHTML, setText, setAttr } from './i18n.js';
import { toast } from './toast.js';
import { showConfirm } from './confirm.js';
import { renderVersionOptions, refreshInstalledVersions, getInstalledMap } from './versions.js';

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
  const gameDir = gameDirInput?.value?.trim() || localStorage.getItem('game_dir') || await invoke('get_game_dir');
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
      setHTML(delBtn, `<span class="action-sticker action-sticker-delete" aria-hidden="true"></span><span>Удалить</span>`);
      setAttr(delBtn, 'title', `Удалить версию ${verId}`);
      delBtn.addEventListener('click', async () => {
        const ok = await showConfirm({
          title: 'Удаление версии',
          message: `Удалить версию <b data-i18n-ignore style="color: var(--color-primary-light);">${escHtml(verId)}</b> и освободить <b style="color: #fff;">${formatBytes(sizeBytes)}</b> места на диске?`,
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
          setHTML(delBtn, `<span class="action-sticker action-sticker-delete" aria-hidden="true"></span><span>Удалить</span>`);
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
  const btnSettings = document.getElementById('btn-settings');
  const modalSettings = document.getElementById('modal-settings');
  const modalSettingsClose = document.getElementById('modal-settings-close');
  const btnSettingsSave = document.getElementById('btn-settings-save');
  const extraJvmArgs = document.getElementById('extra-jvm-args');
  const toggleSnapshots = document.getElementById('toggle-snapshots');
  const quickServerInput = document.getElementById('quick-server-input');

  // Load saved settings
  const savedArgs = localStorage.getItem('extra_jvm_args');
  if (savedArgs && extraJvmArgs) {
    extraJvmArgs.value = savedArgs;
  }

  const showSnapshots = localStorage.getItem('show_snapshots') === 'true';
  if (toggleSnapshots) {
    toggleSnapshots.checked = showSnapshots;
    toggleSnapshots.addEventListener('change', () => {
      localStorage.setItem('show_snapshots', toggleSnapshots.checked);
      renderVersionOptions();
    });
  }

  const toggleModIsolation = document.getElementById('toggle-mod-isolation');
  const isolateMods = localStorage.getItem('isolate_mods') !== 'false';
  if (toggleModIsolation) {
    toggleModIsolation.checked = isolateMods;
    toggleModIsolation.addEventListener('change', () => {
      localStorage.setItem('isolate_mods', toggleModIsolation.checked);
    });
  }

  const savedServer = localStorage.getItem('quick_server');
  if (savedServer && quickServerInput) {
    quickServerInput.value = savedServer;
  }

  // Open modal
  btnSettings.addEventListener('click', async () => {
    modalSettings.classList.remove('hidden');
    await refreshInstalledVersions();
    await loadInstalledVersionsManager();
  });

  // Close modal
  const closeModal = () => {
    modalSettings.classList.add('hidden');
  };
  
  modalSettingsClose.addEventListener('click', closeModal);
  modalSettings.addEventListener('click', (e) => {
    if (e.target === modalSettings) closeModal();
  });

  // Save settings
  btnSettingsSave.addEventListener('click', () => {
    if (extraJvmArgs) {
      localStorage.setItem('extra_jvm_args', extraJvmArgs.value.trim());
    }
    if (quickServerInput) {
      localStorage.setItem('quick_server', quickServerInput.value.trim());
    }
    toast('Настройки сохранены', 'success');
    closeModal();
  });
}
