/**
 * download.js — Listen to Tauri download-progress and download-status events
 */
const { listen } = window.__TAURI__.event;

const progressArea  = document.getElementById('progress-area');
const progressBar   = document.getElementById('progress-bar');
const progressStatus = document.getElementById('progress-status');
const progressCount = document.getElementById('progress-count');
const progressFile  = document.getElementById('progress-file');

export function initDownload() {
  listen('download-progress', ({ payload }) => {
    progressArea.classList.remove('hidden');
    progressBar.classList.remove('is-indeterminate');

    const { file, files_done, files_total } = payload;
    const pct = files_total > 0 ? Math.round((files_done / files_total) * 100) : 0;

    progressBar.style.width = `${pct}%`;
    progressCount.textContent = `${files_done} / ${files_total}`;
    progressFile.textContent = file;
  });

  listen('download-status', ({ payload }) => {
    const status = payload.status || '';
    progressStatus.textContent = status;

    if (status.includes('OptiFine')) {
      progressArea.classList.remove('hidden');
      progressBar.classList.add('is-indeterminate');
      progressCount.textContent = '';
      progressFile.textContent = '';
    }

    if (status === 'Download complete!') {
      progressBar.classList.remove('is-indeterminate');
      progressBar.style.width = '100%';
      progressFile.textContent = '';
    }
  });

}
