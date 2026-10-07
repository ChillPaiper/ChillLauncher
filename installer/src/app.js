/**
 * ChillLauncher Setup — Modern Installer Controller
 */

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// State management
let currentScreenId = 'screen-welcome';
let lastFailedAction = null;
let installationChoice = null;
let installing = false;

// Screen navigation
function showScreen(screenId) {
  const screens = document.querySelectorAll('.installer-screen');
  screens.forEach(s => s.classList.remove('active'));

  const target = document.getElementById(screenId);
  if (target) {
    target.classList.add('active');
    currentScreenId = screenId;
  }
}

function showError(title, message, retryAction = null) {
  const errorTitle = document.getElementById('error-title');
  const errorMsg = document.getElementById('error-message');
  if (errorTitle) errorTitle.textContent = title || 'Произошла ошибка';
  if (errorMsg) errorMsg.textContent = message || 'Не удалось завершить операцию.';
  lastFailedAction = retryAction;
  showScreen('screen-error');
}

// ── DOM Initialization ─────────────────────────────────────────
document.addEventListener('DOMContentLoaded', async () => {
  // Titlebar controls
  const btnMin = document.getElementById('btn-minimize');
  const btnClose = document.getElementById('btn-close');
  if (btnMin) btnMin.addEventListener('click', () => invoke('win_minimize'));
  document.getElementById('btn-maximize')?.addEventListener('click', () => invoke('win_maximize'));
  if (btnClose) btnClose.addEventListener('click', () => invoke('win_close'));

  // Install directory
  const installDirInput = document.getElementById('install-dir-input');
  try {
    const defaultDir = await invoke('get_default_install_dir');
    if (installDirInput && defaultDir) {
      installDirInput.value = defaultDir;
    }
  } catch (err) {
    console.error('Failed to get default install dir:', err);
  }

  // Browse button
  const btnBrowse = document.getElementById('btn-browse');
  if (btnBrowse) {
    btnBrowse.addEventListener('click', async () => {
      try {
        const chosen = await invoke('select_install_folder');
        if (chosen && installDirInput) {
          let target = chosen;
          const normalized = target.replace(/\\/g, '/').toLowerCase();
          if (!normalized.endsWith('/chilllauncher')) {
            target = target.replace(/[\\/]+$/, '') + '\\ChillLauncher';
          }
          installDirInput.value = target;
        }
      } catch (err) {
        console.error('Folder picker error:', err);
      }
    });
  }

  // Start install button
  const btnStartInstall = document.getElementById('btn-start-install');
  if (btnStartInstall) {
    btnStartInstall.addEventListener('click', () => {
      requestInstallation();
    });
  }

  document.getElementById('btn-confirm-clean').addEventListener('click', () => startLauncherInstallation());
  document.getElementById('btn-cancel-clean').addEventListener('click', () => {
    installationChoice = null; showScreen('screen-welcome');
  });
  // Download Java button
  const btnDownloadJava = document.getElementById('btn-download-java');
  if (btnDownloadJava) {
    btnDownloadJava.addEventListener('click', () => {
      startJavaDownloadAndInstall();
    });
  }

  // Finish button
  const btnFinish = document.getElementById('btn-finish');
  if (btnFinish) {
    btnFinish.addEventListener('click', async () => {
      const launchApp = document.getElementById('chk-launch-app')?.checked ?? true;
      const createDesktopShortcut = document.getElementById('chk-desktop-shortcut')?.checked ?? false;
      try {
        await invoke('launch_app_and_exit', { launchApp, createDesktopShortcut });
      } catch (error) {
        showError('Не удалось завершить установку', String(error));
      }
    });
  }

  // Error screen buttons
  const btnRetry = document.getElementById('btn-retry');
  if (btnRetry) {
    btnRetry.addEventListener('click', () => {
      if (lastFailedAction) {
        lastFailedAction();
      } else {
        showScreen('screen-welcome');
      }
    });
  }

  const btnErrorClose = document.getElementById('btn-error-close');
  if (btnErrorClose) {
    btnErrorClose.addEventListener('click', () => {
      invoke('win_close');
    });
  }

  // Listen to Java download progress stream
  try {
    await listen('java-dl-progress', (event) => {
      const payload = event.payload;
      const percent = payload.percent || 0;
      const downloadedMB = (payload.downloaded / (1024 * 1024)).toFixed(1);
      const totalMB = (payload.total / (1024 * 1024)).toFixed(1);
      const speed = (payload.speed_mb_s || 0).toFixed(1);

      const bar = document.getElementById('java-progress-bar');
      const percentEl = document.getElementById('dl-percent');
      const sizeEl = document.getElementById('dl-size');
      const speedEl = document.getElementById('dl-speed');

      if (bar) bar.style.width = `${percent}%`;
      if (percentEl) percentEl.textContent = `${percent}%`;
      if (sizeEl) sizeEl.textContent = `${downloadedMB} / ${totalMB} МБ`;
      if (speedEl) speedEl.textContent = `${speed} МБ/с`;
    });
  } catch (err) {
    console.error('Failed to register java download listener:', err);
  }

  // Listen to Launcher download progress stream
  try {
    await listen('launcher-dl-progress', (event) => {
      const payload = event.payload;
      const percent = payload.percent || 0;
      const downloadedMB = (payload.downloaded / (1024 * 1024)).toFixed(1);
      const totalMB = (payload.total / (1024 * 1024)).toFixed(1);
      const speed = (payload.speed_mb_s || 0).toFixed(1);

      const bar = document.getElementById('launcher-dl-progress-bar');
      const percentEl = document.getElementById('launcher-dl-percent');
      const sizeEl = document.getElementById('launcher-dl-size');
      const speedEl = document.getElementById('launcher-dl-speed');

      if (bar) bar.style.width = `${percent}%`;
      if (percentEl) percentEl.textContent = `${percent}%`;
      if (sizeEl) sizeEl.textContent = `${downloadedMB} / ${totalMB} МБ`;
      if (speedEl) speedEl.textContent = `${speed} МБ/с`;
    });
  } catch (err) {
    console.error('Failed to register launcher download listener:', err);
  }
});

// ── Java Verification Sequence ─────────────────────────────────
async function runJavaCheckSequence() {
  showScreen('screen-checking-java');
  const checkStatusText = document.getElementById('check-status-text');
  const checkItemCompat = document.getElementById('check-item-compat');
  const checkCompatText = document.getElementById('check-compat-text');

  if (checkStatusText) checkStatusText.textContent = 'Сканирование установленных сред исполнения...';
  if (checkItemCompat) checkItemCompat.classList.add('hidden');

  try {
    // Artificial small delay for visual feedback
    await new Promise(r => setTimeout(r, 600));

    const result = await invoke('check_system_java');
    console.log('Java check result:', result);

    if (result.compatible) {
      if (checkCompatText) {
        checkCompatText.textContent = `✓ Найдена подходящая Java ${result.major || 21}`;
      }
      if (checkItemCompat) checkItemCompat.classList.remove('hidden');

      // Short delay so the user sees the success badge
      await new Promise(r => setTimeout(r, 800));

      // Proceed straight to launcher install
      startLauncherInstallation();
    } else {
      // Missing or incompatible
      await new Promise(r => setTimeout(r, 400));
      showScreen('screen-missing-java');
    }
  } catch (err) {
    console.error('Java check error:', err);
    showError('Ошибка проверки Java', String(err), () => runJavaCheckSequence());
  }
}

// ── Java Download & Background Setup ───────────────────────────
async function startJavaDownloadAndInstall() {
  showScreen('screen-downloading-java');

  // Reset progress visuals
  const bar = document.getElementById('java-progress-bar');
  const percentEl = document.getElementById('dl-percent');
  const sizeEl = document.getElementById('dl-size');
  const speedEl = document.getElementById('dl-speed');
  if (bar) bar.style.width = '0%';
  if (percentEl) percentEl.textContent = '0%';
  if (sizeEl) sizeEl.textContent = 'Подключение к Adoptium...';
  if (speedEl) speedEl.textContent = '0.0 МБ/с';

  try {
    await invoke('download_java');
  } catch (err) {
    console.error('Java download error:', err);
    showError('Не удалось скачать Java', `Проверьте подключение к интернету: ${err}`, () => startJavaDownloadAndInstall());
    return;
  }

  // Now install MSI silently
  showScreen('screen-installing-java');
  const statusEl = document.getElementById('java-install-status-text');
  if (statusEl) statusEl.textContent = 'Фоновая настройка Eclipse Adoptium Temurin 21 LTS...';

  try {
    const installRes = await invoke('install_java');
    console.log('Java install finished:', installRes);

    await new Promise(r => setTimeout(r, 1000));
    // Now install launcher
    startLauncherInstallation();
  } catch (err) {
    console.error('Java install error:', err);
    showError('Ошибка установки Java', String(err), () => startJavaDownloadAndInstall());
  }
}

// ── Launcher Installation ──────────────────────────────────────
function requestInstallation() {
  if (installing) return;
  installationChoice = {
    targetDir: document.getElementById('install-dir-input').value,
    cleanInstall: document.getElementById('chk-clean-install').checked,
  };
  if (installationChoice.cleanInstall) {
    document.getElementById('clean-target').textContent = installationChoice.targetDir;
    showScreen('screen-clean-warning');
  } else void startLauncherInstallation();
}
async function startLauncherInstallation() {
  if (installing || !installationChoice) return;
  installing = true;
  document.getElementById('btn-close').disabled = true;
  showScreen('screen-installing-launcher');

  const installDirInput = document.getElementById('install-dir-input');
  const { targetDir, cleanInstall } = installationChoice;
  try {
    await new Promise(r => setTimeout(r, 600));

    await invoke('install_launcher', {
      targetDir, cleanInstall,
    });

    await new Promise(r => setTimeout(r, 600));
    showScreen('screen-success');
  } catch (err) {
    console.error('Launcher installation error:', err);
    showError('Ошибка установки ChillLauncher', String(err), () => startLauncherInstallation());
  } finally { installing = false; document.getElementById('btn-close').disabled = false; }
}
