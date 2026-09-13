/**
 * ChillLauncher — Content Management System
 * Integrates Modrinth API v2 for Mods, Shaders, and Texture/Resource Packs.
 */

import { toast } from './toast.js';
import { showConfirm } from './confirm.js';
import { getSelectedVersion } from './versions.js';

const { invoke } = window.__TAURI__.core;

let currentCategory = 'mods'; // 'mods' | 'shaders' | 'resourcepacks'
let currentTab = 'catalog';    // 'catalog' | 'installed'
let searchDebounceTimer = null;
let installedContentCache = [];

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
  if (!bytes || bytes <= 0) return '0 КБ';
  const k = 1024;
  const sizes = ['Б', 'КБ', 'МБ', 'ГБ'];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return parseFloat((bytes / Math.pow(k, i)).toFixed(1)) + ' ' + sizes[i];
}

function getGameDir() {
  const input = document.getElementById('game-dir-input');
  return input?.value?.trim() || localStorage.getItem('game_dir') || '';
}

export function isModIsolationEnabled() {
  return localStorage.getItem('isolate_mods') !== 'false';
}

export function getActiveSubfolder() {
  if (currentCategory !== 'mods') return null;
  if (!isModIsolationEnabled()) return null;
  const ver = getSelectedVersion();
  return ver ? ver.id : null;
}

export function getActiveLoader() {
  const select = document.getElementById('loader-select');
  return select ? select.value : 'vanilla';
}

function getCategoryMeta() {
  switch (currentCategory) {
    case 'shaders':
      return {
        type: 'shader',
        label: 'Шейдер',
        labelPlural: 'Шейдеры',
        folderName: '📁 Папка Shaders',
        icon: '✨',
        placeholder: 'Поиск шейдеров на Modrinth (Complementary, BSL, Bliss, AstraLex)...',
        emptyCatalog: 'Шейдеры не найдены. Попробуйте изменить поисковый запрос.',
        emptyInstalled: 'Папка шейдеров пуста. Выберите шейдеры в каталоге Modrinth или скопируйте файлы в shaderpacks!',
        requiresLoader: false,
      };
    case 'resourcepacks':
      return {
        type: 'resourcepack',
        label: 'Текстур-пак',
        labelPlural: 'Текстур-паки',
        folderName: '📁 Папка Resourcepacks',
        icon: '🎨',
        placeholder: 'Поиск текстур-паков на Modrinth (Bare Bones, Faithful, Fresh Animations)...',
        emptyCatalog: 'Текстур-паки не найдены. Попробуйте изменить поисковый запрос.',
        emptyInstalled: 'Папка текстур-паков пуста. Выберите текстуры в каталоге Modrinth или скопируйте файлы в resourcepacks!',
        requiresLoader: false,
      };
    default:
      return {
        type: 'mod',
        label: 'Мод',
        labelPlural: 'Моды',
        folderName: '📁 Папка Mods',
        icon: '🧩',
        placeholder: 'Поиск модов на Modrinth (Sodium, Iris, JEI, JourneyMap)...',
        emptyCatalog: 'Моды не найдены. Попробуйте изменить поисковый запрос или фильтры.',
        emptyInstalled: 'Папка модов пуста. Перейдите во вкладку «Каталог Modrinth» для установки или скопируйте файлы .jar вручную!',
        requiresLoader: true,
      };
  }
}

// ── Modrinth API ─────────────────────────────────────────────

async function searchModrinth(query = '') {
  const ver = getSelectedVersion();
  const mcVersion = ver ? ver.id : null;
  const loader = getActiveLoader();
  const meta = getCategoryMeta();

  const facets = [[`project_type:${meta.type}`]];
  if (mcVersion) {
    facets.push([`versions:${mcVersion}`]);
  }
  if (meta.requiresLoader && loader && loader !== 'vanilla') {
    facets.push([`categories:${loader}`]);
  }

  const facetsEncoded = encodeURIComponent(JSON.stringify(facets));
  const qEncoded = encodeURIComponent(query.trim());
  const url = `https://api.modrinth.com/v2/search?query=${qEncoded}&facets=${facetsEncoded}&limit=24&index=relevance`;

  const resp = await fetch(url);
  if (!resp.ok) {
    throw new Error(`Modrinth API status: ${resp.status}`);
  }
  const data = await resp.json();
  return data.hits || [];
}

async function getProjectLatestFile(projectId) {
  const ver = getSelectedVersion();
  const mcVersion = ver ? ver.id : null;
  const loader = getActiveLoader();
  const meta = getCategoryMeta();

  const fetchVersions = async (useFilters = true) => {
    let url = `https://api.modrinth.com/v2/project/${projectId}/version`;
    const params = [];
    if (useFilters) {
      if (meta.requiresLoader && loader && loader !== 'vanilla') {
        params.push(`loaders=${encodeURIComponent(JSON.stringify([loader]))}`);
      }
      if (mcVersion) {
        params.push(`game_versions=${encodeURIComponent(JSON.stringify([mcVersion]))}`);
      }
    }
    if (params.length > 0) {
      url += '?' + params.join('&');
    }

    const resp = await fetch(url);
    if (!resp.ok) return [];
    const data = await resp.json();
    return Array.isArray(data) ? data : [];
  };

  let versions = await fetchVersions(true);
  // Fallback if strict MC version matching gave no results for shaders/textures
  if (versions.length === 0 && !meta.requiresLoader) {
    versions = await fetchVersions(false);
  }

  if (versions.length === 0) {
    throw new Error(`Подходящий файл для версии ${mcVersion || 'игры'} не найден на Modrinth`);
  }

  const latest = versions[0];
  if (!latest.files || latest.files.length === 0) {
    throw new Error('Файлы сборщика отсутствуют на Modrinth');
  }

  const primaryFile = latest.files.find(f => f.primary) || latest.files[0];
  return {
    versionNumber: latest.version_number,
    filename: primaryFile.filename,
    url: primaryFile.url,
    size: primaryFile.size,
  };
}

// ── Check if item is installed ───────────────────────────────

function isItemInstalled(project) {
  const slug = (project.slug || '').toLowerCase();
  const title = (project.title || '').toLowerCase().replace(/[^a-z0-9]/g, '');

  return installedContentCache.some(m => {
    const fn = m.filename.toLowerCase();
    const clean = m.name.toLowerCase().replace(/[^a-z0-9]/g, '');
    return fn.includes(slug) || (title.length > 3 && clean.includes(title));
  });
}

// ── Render Catalog ───────────────────────────────────────────

export async function loadCatalog(query = '') {
  const grid = document.getElementById('mods-catalog-grid');
  const emptyState = document.getElementById('mods-catalog-empty');
  const loadingState = document.getElementById('mods-catalog-loading');
  if (!grid) return;

  grid.innerHTML = '';
  if (loadingState) loadingState.classList.remove('hidden');
  if (emptyState) emptyState.classList.add('hidden');

  const ver = getSelectedVersion();
  const loader = getActiveLoader();
  const infoEl = document.getElementById('mods-catalog-info');
  const meta = getCategoryMeta();

  if (infoEl) {
    const verText = ver ? ver.id : 'Все версии';
    if (meta.requiresLoader) {
      const loaderText = loader === 'vanilla' ? 'Vanilla' : loader.toUpperCase();
      infoEl.textContent = `${meta.labelPlural} • ${verText} • ${loaderText} ${isModIsolationEnabled() ? '(Изолировано)' : ''}`;
    } else {
      infoEl.textContent = `${meta.labelPlural} • ${verText}`;
    }
  }

  try {
    const hits = await searchModrinth(query);
    if (loadingState) loadingState.classList.add('hidden');

    if (hits.length === 0) {
      if (emptyState) {
        emptyState.classList.remove('hidden');
        emptyState.textContent = meta.emptyCatalog;
      }
      return;
    }

    hits.forEach(item => {
      const card = document.createElement('div');
      card.className = 'mod-card';

      const iconUrl = item.icon_url || 'assets/logo.png';
      const installed = isItemInstalled(item);

      const downloadsFormatted = item.downloads >= 1000000
        ? (item.downloads / 1000000).toFixed(1) + 'M'
        : item.downloads >= 1000
        ? (item.downloads / 1000).toFixed(0) + 'k'
        : item.downloads;

      // Safe DOM construction
      const cardTop = document.createElement('div');
      cardTop.className = 'mod-card-top';

      const img = document.createElement('img');
      img.className = 'mod-icon';
      img.src = (iconUrl.startsWith('https://') || iconUrl.startsWith('assets/')) ? iconUrl : 'assets/logo.png';
      img.alt = item.title || meta.label;
      img.onerror = () => { img.src = 'assets/logo.png'; };
      cardTop.appendChild(img);

      const headerInfo = document.createElement('div');
      headerInfo.className = 'mod-header-info';

      const titleEl = document.createElement('div');
      titleEl.className = 'mod-title';
      titleEl.textContent = item.title || 'Без названия';
      titleEl.title = item.title || '';
      headerInfo.appendChild(titleEl);

      const authorEl = document.createElement('div');
      authorEl.className = 'mod-author';
      authorEl.textContent = 'автор: ';
      const authorSpan = document.createElement('span');
      authorSpan.textContent = item.author || 'Неизвестен';
      authorEl.appendChild(authorSpan);
      headerInfo.appendChild(authorEl);

      cardTop.appendChild(headerInfo);
      card.appendChild(cardTop);

      const desc = document.createElement('p');
      desc.className = 'mod-desc';
      desc.textContent = item.description || 'Описание отсутствует.';
      card.appendChild(desc);

      const footer = document.createElement('div');
      footer.className = 'mod-card-footer';

      const stats = document.createElement('div');
      stats.className = 'mod-stats';

      const statDl = document.createElement('span');
      statDl.className = 'mod-stat';
      statDl.title = 'Скачиваний';
      statDl.textContent = `⬇ ${downloadsFormatted}`;
      stats.appendChild(statDl);

      const statCat = document.createElement('span');
      statCat.className = 'mod-stat';
      statCat.title = 'Категория';
      statCat.textContent = (item.categories && item.categories[0]) || meta.type;
      stats.appendChild(statCat);

      footer.appendChild(stats);

      const installBtn = document.createElement('button');
      installBtn.className = `btn-install-mod ${installed ? 'is-installed' : ''}`;
      installBtn.dataset.projectId = item.project_id || item.slug || '';
      installBtn.textContent = installed ? '✓ Установлен' : 'Установить';
      footer.appendChild(installBtn);

      card.appendChild(footer);
      if (!installed) {
        installBtn.addEventListener('click', async () => {
          await installContent(item, installBtn);
        });
      } else {
        installBtn.disabled = true;
      }

      grid.appendChild(card);
    });

  } catch (err) {
    if (loadingState) loadingState.classList.add('hidden');
    if (emptyState) {
      emptyState.classList.remove('hidden');
      emptyState.textContent = `Ошибка поиска: ${err.message || err}`;
    }
  }
}

// ── Install Content (Mod, Shader, or Texturepack) ────────────

async function installContent(project, buttonEl) {
  const gameDir = getGameDir();
  if (!gameDir) {
    toast('Папка игры не настроена', 'error');
    return;
  }

  const meta = getCategoryMeta();
  const loader = getActiveLoader();
  if (meta.requiresLoader && loader === 'vanilla') {
    toast('Внимание: на Vanilla моды не работают. Переключите лоадер на Fabric, Forge или NeoForge.', 'warning');
  }

  const subfolder = getActiveSubfolder();

  try {
    buttonEl.disabled = true;
    buttonEl.textContent = 'Поиск файла...';

    const fileInfo = await getProjectLatestFile(project.project_id || project.slug);
    buttonEl.textContent = 'Загрузка...';

    await invoke('download_mod_file', {
      gameDir,
      url: fileInfo.url,
      filename: fileInfo.filename,
      subfolder,
      contentType: currentCategory,
    });

    toast(`${meta.label} «${project.title}» успешно установлен!`, 'success');
    buttonEl.textContent = '✓ Установлен';
    buttonEl.classList.add('is-installed');

    await refreshInstalledMods();
  } catch (err) {
    console.error('Failed to install content:', err);
    toast(`Ошибка установки: ${err.message || err}`, 'error');
    buttonEl.disabled = false;
    buttonEl.textContent = 'Установить';
  }
}

// ── All Content Counts & Scanner ─────────────────────────────

export async function updateAllContentCounts() {
  const gameDir = getGameDir();
  const subfolder = getActiveSubfolder();
  if (!gameDir) return { mods: 0, shaders: 0, resourcepacks: 0, total: 0 };

  try {
    const [mods, shaders, resourcepacks] = await Promise.all([
      invoke('list_mods', { gameDir, subfolder, contentType: 'mods' }).catch(() => []),
      invoke('list_mods', { gameDir, subfolder, contentType: 'shaders' }).catch(() => []),
      invoke('list_mods', { gameDir, subfolder, contentType: 'resourcepacks' }).catch(() => []),
    ]);

    const mCount = (mods || []).length;
    const sCount = (shaders || []).length;
    const rCount = (resourcepacks || []).length;
    const total = mCount + sCount + rCount;

    // Update sidebar badge and tooltip
    const sidebarBadge = document.getElementById('sidebar-mods-count');
    const sidebarBtn = document.getElementById('btn-mods-manager');
    if (sidebarBadge) {
      sidebarBadge.textContent = total;
    }
    if (sidebarBtn) {
      sidebarBtn.title = `Моды и ресурсы: всего ${total} (Моды: ${mCount}, Шейдеры: ${sCount}, Текстур-паки: ${rCount})`;
    }

    // Update modal category chips count badges
    const chipMods = document.getElementById('chip-count-mods');
    const chipShaders = document.getElementById('chip-count-shaders');
    const chipPacks = document.getElementById('chip-count-resourcepacks');
    if (chipMods) chipMods.textContent = mCount;
    if (chipShaders) chipShaders.textContent = sCount;
    if (chipPacks) chipPacks.textContent = rCount;

    // Update modal installed tab count badge
    const countBadge = document.getElementById('installed-mods-count');
    if (countBadge) {
      const activeCount = currentCategory === 'mods' ? mCount : currentCategory === 'shaders' ? sCount : rCount;
      countBadge.textContent = activeCount;
    }

    return { mods: mCount, shaders: sCount, resourcepacks: rCount, total };
  } catch (err) {
    console.error('Failed to scan content counts:', err);
    return { mods: 0, shaders: 0, resourcepacks: 0, total: 0 };
  }
}

// ── Installed Items List ─────────────────────────────────────

export async function refreshInstalledMods() {
  const gameDir = getGameDir();
  const subfolder = getActiveSubfolder();
  const listEl = document.getElementById('installed-mods-list');
  const countBadge = document.getElementById('installed-mods-count');
  const emptyEl = document.getElementById('installed-mods-empty');
  const meta = getCategoryMeta();

  if (!gameDir) return;

  try {
    const list = await invoke('list_mods', {
      gameDir,
      subfolder,
      contentType: currentCategory,
    }) || [];
    installedContentCache = list;

    if (countBadge) {
      countBadge.textContent = list.length;
    }

    // Scan and update badges for all 3 categories (mods, shaders, texturepacks)
    await updateAllContentCounts();

    if (!listEl) return;
    listEl.innerHTML = '';

    if (list.length === 0) {
      if (emptyEl) {
        emptyEl.classList.remove('hidden');
        emptyEl.textContent = meta.emptyInstalled;
      }
      return;
    }

    if (emptyEl) emptyEl.classList.add('hidden');

    list.forEach(item => {
      const row = document.createElement('div');
      row.className = `installed-mod-item ${item.enabled ? '' : 'is-disabled'}`;

      const left = document.createElement('div');
      left.className = 'installed-mod-left';

      const icon = document.createElement('div');
      icon.className = 'mod-file-icon';
      icon.textContent = meta.icon;
      left.appendChild(icon);

      const metaDiv = document.createElement('div');
      metaDiv.className = 'installed-mod-meta';

      const nameEl = document.createElement('div');
      nameEl.className = 'installed-mod-name';
      nameEl.title = item.filename;
      nameEl.textContent = item.name;
      metaDiv.appendChild(nameEl);

      const details = document.createElement('div');
      details.className = 'installed-mod-details';

      const sizeSpan = document.createElement('span');
      sizeSpan.className = 'mod-file-size';
      sizeSpan.textContent = formatBytes(item.size);
      details.appendChild(sizeSpan);

      const statusTag = document.createElement('span');
      statusTag.className = `mod-status-tag ${item.enabled ? 'tag-enabled' : 'tag-disabled'}`;
      statusTag.textContent = item.enabled ? 'Активен' : 'Отключен';
      details.appendChild(statusTag);

      metaDiv.appendChild(details);
      left.appendChild(metaDiv);
      row.appendChild(left);

      const actions = document.createElement('div');
      actions.className = 'installed-mod-actions';

      const labelSwitch = document.createElement('label');
      labelSwitch.className = 'switch';
      labelSwitch.title = item.enabled ? `Отключить ${meta.label.toLowerCase()}` : `Включить ${meta.label.toLowerCase()}`;

      const toggle = document.createElement('input');
      toggle.type = 'checkbox';
      toggle.className = 'mod-toggle-input';
      toggle.checked = !!item.enabled;

      const sliderRound = document.createElement('span');
      sliderRound.className = 'slider-round';

      labelSwitch.appendChild(toggle);
      labelSwitch.appendChild(sliderRound);
      actions.appendChild(labelSwitch);

      const delBtn = document.createElement('button');
      delBtn.className = 'btn-delete-mod';
      delBtn.title = `Удалить ${meta.label.toLowerCase()}`;
      delBtn.innerHTML = `<img src="assets/trash.png" width="14" height="14" alt="Удалить" style="image-rendering: pixelated; vertical-align: middle;" />`;
      actions.appendChild(delBtn);

      row.appendChild(actions);

      // Toggle switch
      toggle.addEventListener('change', async () => {
        try {
          const nowEnabled = await invoke('toggle_mod', {
            gameDir,
            filename: item.filename,
            subfolder,
            contentType: currentCategory,
          });
          toast(`${meta.label} «${item.name}» ${nowEnabled ? 'включен' : 'отключен'}`, 'info');
          await refreshInstalledMods();
        } catch (err) {
          toast(`Ошибка изменения статуса: ${err}`, 'error');
          toggle.checked = !toggle.checked;
        }
      });

      // Delete button
      delBtn.addEventListener('click', async () => {
        const ok = await showConfirm({
          title: `Удаление: ${meta.label}`,
          message: `Вы действительно хотите удалить ${meta.label.toLowerCase()} <b style="color: var(--color-primary-light);">${escHtml(item.name)}</b> (${formatBytes(item.size)})?`,
          confirmText: 'Удалить',
          cancelText: 'Отмена',
          danger: true,
        });

        if (!ok) return;

        try {
          await invoke('delete_mod', {
            gameDir,
            filename: item.filename,
            subfolder,
            contentType: currentCategory,
          });
          toast(`${meta.label} «${item.name}» удален`, 'success');
          await refreshInstalledMods();
          if (currentTab === 'catalog') {
            loadCatalog(document.getElementById('mods-search-input')?.value || '');
          }
        } catch (err) {
          toast(`Ошибка при удалении: ${err}`, 'error');
        }
      });

      listEl.appendChild(row);
    });

  } catch (err) {
    console.error('Failed to list installed content:', err);
    if (emptyEl) {
      emptyEl.classList.remove('hidden');
      emptyEl.textContent = `Ошибка загрузки списка: ${err}`;
    }
  }
}

// ── Update Folder Button & Search UI ─────────────────────────

function updateCategoryUI() {
  const meta = getCategoryMeta();
  const btnOpenFolder = document.getElementById('btn-mods-open-folder');
  const searchInput = document.getElementById('mods-search-input');

  if (btnOpenFolder) {
    btnOpenFolder.textContent = meta.folderName;
    btnOpenFolder.title = `Открыть папку ${meta.labelPlural.toLowerCase()} в Проводнике`;
  }
  if (searchInput) {
    searchInput.placeholder = meta.placeholder;
  }
}

// ── Initialization ───────────────────────────────────────────

export function initModsManager() {
  const btnOpenModsModal = document.getElementById('btn-mods-manager');
  const modalMods = document.getElementById('modal-mods');
  const modalClose = document.getElementById('modal-mods-close');
  const tabCatalog = document.getElementById('tab-mods-catalog');
  const tabInstalled = document.getElementById('tab-mods-installed');
  const panelCatalog = document.getElementById('panel-mods-catalog');
  const panelInstalled = document.getElementById('panel-mods-installed');
  const searchInput = document.getElementById('mods-search-input');
  const btnOpenFolder = document.getElementById('btn-mods-open-folder');

  if (!modalMods) return;

  const closeModal = () => modalMods.classList.add('hidden');
  const openModal = async () => {
    modalMods.classList.remove('hidden');
    updateCategoryUI();
    await refreshInstalledMods();
    if (currentTab === 'catalog') {
      loadCatalog(searchInput?.value || '');
    }
  };

  if (btnOpenModsModal) {
    btnOpenModsModal.addEventListener('click', openModal);
  }

  if (modalClose) {
    modalClose.addEventListener('click', closeModal);
  }

  modalMods.addEventListener('click', (e) => {
    if (e.target === modalMods) closeModal();
  });

  // Category chips (Mods / Shaders / Resourcepacks)
  const chips = document.querySelectorAll('.category-chip');
  chips.forEach(chip => {
    chip.addEventListener('click', async () => {
      chips.forEach(c => c.classList.remove('active'));
      chip.classList.add('active');
      currentCategory = chip.dataset.type || 'mods';
      updateCategoryUI();
      await refreshInstalledMods();
      if (currentTab === 'catalog') {
        loadCatalog(searchInput?.value || '');
      }
    });
  });

  // Open folder button
  if (btnOpenFolder) {
    btnOpenFolder.addEventListener('click', async () => {
      const gameDir = getGameDir();
      const subfolder = getActiveSubfolder();
      if (!gameDir) return;
      try {
        await invoke('open_mods_folder', {
          gameDir,
          subfolder,
          contentType: currentCategory,
        });
      } catch (err) {
        toast(`Ошибка открытия папки: ${err}`, 'error');
      }
    });
  }

  // Tabs switching (Catalog vs Installed)
  if (tabCatalog && tabInstalled) {
    tabCatalog.addEventListener('click', () => {
      currentTab = 'catalog';
      tabCatalog.classList.add('active');
      tabInstalled.classList.remove('active');
      panelCatalog?.classList.remove('hidden');
      panelInstalled?.classList.add('hidden');
      loadCatalog(searchInput?.value || '');
    });

    tabInstalled.addEventListener('click', () => {
      currentTab = 'installed';
      tabInstalled.classList.add('active');
      tabCatalog.classList.remove('active');
      panelInstalled?.classList.remove('hidden');
      panelCatalog?.classList.add('hidden');
      refreshInstalledMods();
    });
  }

  // Debounced search input
  if (searchInput) {
    searchInput.addEventListener('input', () => {
      clearTimeout(searchDebounceTimer);
      searchDebounceTimer = setTimeout(() => {
        loadCatalog(searchInput.value);
      }, 350);
    });
  }

  // Re-run search/installed check on version/loader change
  const verSelect = document.getElementById('version-select');
  const loaderSelect = document.getElementById('loader-select');
  const gameDirInput = document.getElementById('game-dir-input');

  const onEnvironmentChanged = async () => {
    await updateAllContentCounts();
    if (!modalMods.classList.contains('hidden')) {
      await refreshInstalledMods();
      if (currentTab === 'catalog') {
        loadCatalog(searchInput?.value || '');
      }
    }
  };

  if (verSelect) {
    verSelect.addEventListener('change', onEnvironmentChanged);
  }
  if (loaderSelect) {
    loaderSelect.addEventListener('change', onEnvironmentChanged);
  }
  if (gameDirInput) {
    gameDirInput.addEventListener('change', onEnvironmentChanged);
  }

  // Initial UI state & content check
  updateCategoryUI();
  updateAllContentCounts().catch(console.error);
}
