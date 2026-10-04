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
    if (busy) return;
    const next = normalizeSource(select.value);
    busy = true;
    select.disabled = true;
    if (refresh) refresh.disabled = true;
    try {
      await invoke('set_download_source', { source: next });
      source = next;
      localStorage.setItem(storageKey, source);
      update();
      await initVersions();
    } catch (error) {
      update();
      toast(`Не удалось выбрать источник загрузки: ${error}`, 'error');
    } finally {
      busy = false;
      select.disabled = false;
      if (refresh) refresh.disabled = false;
    }
  });
  refresh?.addEventListener('click', async () => {
    if (busy) return;
    busy = true;
    refresh.disabled = true;
    try { await initVersions(); }
    finally { busy = false; refresh.disabled = false; }
  });
}
