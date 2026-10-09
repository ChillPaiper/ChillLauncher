import { setText } from './i18n.js';
import { initVersions } from './versions.js';
import { toast } from './toast.js';

export const DEFAULT_WISP = 'wss://wisp.mercurywork.shop/';
export const readProxySettings = () => ({
  enabled: localStorage.getItem('chill_gust_proxy') === 'true',
  endpoint: localStorage.getItem('chill_gust_endpoint') || DEFAULT_WISP,
});

export function renderDownloadProxyNote() {
  const enabled = document.getElementById('toggle-gust-proxy').checked;
  document.getElementById('gust-proxy-endpoint').disabled = !enabled;
  setText(document.getElementById('download-proxy-note'), enabled
    ? 'Скачивание через GUST/WISP. Настройка применится после сохранения.'
    : 'Прямое скачивание с официальных сайтов Microsoft / Mojang и загрузчиков модов.');
}

export async function applyDownloadProxy(settings) {
  await window.__TAURI__.core.invoke('set_gust_proxy', settings);
}

export async function initDownloadProxy() {
  const settings = readProxySettings();
  document.getElementById('toggle-gust-proxy').checked = settings.enabled;
  document.getElementById('gust-proxy-endpoint').value = settings.endpoint;
  try { await applyDownloadProxy(settings); }
  catch (error) { toast(`Не удалось применить настройки прокси: ${error}`, 'error'); }
  // Migrate away from the removed mirror preference.
  localStorage.removeItem('chill_download_source');
  renderDownloadProxyNote();
  document.getElementById('toggle-gust-proxy').addEventListener('change', renderDownloadProxyNote);
  const refresh = document.getElementById('btn-refresh-versions');
  refresh.addEventListener('click', async () => {
    if (refresh.disabled) return;
    refresh.disabled = true;
    try { await initVersions(); }
    finally { refresh.disabled = false; }
  });
}
