import { setText } from './i18n.js';
import { initVersions } from './versions.js';
import { toast } from './toast.js';

export const SOURCE_IDS = ['auto', 'official', 'drive', 'vps', 'bmclapi'];
export const normalizeSource = value => SOURCE_IDS.includes(value) ? value : 'auto';
const storageKey = 'chill_download_source';
const notes = {
  auto: 'Автоматический выбор: наш сервер, официальные сайты, BMCLAPI и Google Drive.',
  official: 'Прямая загрузка с официальных сайтов Minecraft и загрузчиков модов.',
  drive: 'Файлы из Google Drive передаются через наш сервер. Вход в Google не требуется.',
  vps: 'Наш сервер использует свой кеш, Google Drive и проверенные зеркала.',
  bmclapi: 'Зеркало BMCLAPI для Minecraft, библиотек и поддерживаемых загрузчиков. Остальные файлы загружаются через резервные источники.',
};

export function renderDownloadSourceNote() {
  const select = document.getElementById('download-source-select');
  setText(document.getElementById('download-source-note'), notes[normalizeSource(select.value)]);
}

export async function applyDownloadSource(value) {
  const source = normalizeSource(value);
  await window.__TAURI__.core.invoke('set_download_source', { source });
  return source;
}

export async function initDownloadSources() {
  const { invoke } = window.__TAURI__.core;
  const select = document.getElementById('download-source-select');
  const note = document.getElementById('download-source-note');
  const refresh = document.getElementById('btn-refresh-versions');
  let source = normalizeSource(localStorage.getItem(storageKey));
  let busy = false;
  const update = () => {
    if (select) select.value = source;
    if (note) setText(note, notes[source]);
  };
  try {
    await invoke('set_download_source', { source });
  } catch (error) {
    source = 'auto';
    toast(`Не удалось выбрать источник загрузки: ${error}`, 'error');
  }
  update();
  select?.addEventListener('change', async () => {
    renderDownloadSourceNote();
  });
  refresh?.addEventListener('click', async () => {
    if (busy) return;
    busy = true;
    refresh.disabled = true;
    try { await initVersions(); }
    finally { busy = false; refresh.disabled = false; }
  });
}
