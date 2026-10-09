import { setText, setAttr } from './i18n.js';
/**
 * CraftLauncher — Main Application Entry
 * Orchestrates all modules and initializes the launcher.
 */
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
import { initAccounts, loadAccounts, getActiveAccount } from './accounts.js';
import { initVersions, getSelectedVersion, getSelectedFabricLoader, getSelectedForgeVersion, getSelectedNeoForgeVersion, getSelectedForgeOptiFine, getInstalledMap, refreshInstalledVersions, isCurrentCombinationInstalled } from './versions.js';
import { initDownload } from './download.js';
import { initSettings } from './settings.js';
import { initLogs, onGameLaunchStarted } from './logs.js';
import { initThemes } from './themes.js';
import { initSeasonalWeather } from './seasonal-weather.js';
import { initModsManager, updateAllContentCounts } from './mods.js';
import { initSkinManager, loadActiveAccountSkin } from './skins.js';
import { initCustomSelects } from './custom-select.js';
import { showConfirm } from './confirm.js';
import { toast } from './toast.js';
import { initRooms } from './rooms.js';
import { initI18n } from './i18n.js';
import { initDownloadProxy } from './download-proxy.js';
import { initLauncherUpdates } from './updates.js';
import { initPlatform } from './platform.js';

// ── Titlebar Controls ────────────────────────────────────────
document.getElementById('btn-minimize').addEventListener('click', () => invoke('win_minimize'));
document.getElementById('btn-maximize').addEventListener('click', () => invoke('win_maximize'));
document.getElementById('btn-close').addEventListener('click', () => invoke('win_close'));

document.getElementById('titlebar').addEventListener('mousedown', (e) => {
  if (e.target.closest('.titlebar-btn')) return;
  invoke('win_drag');
});

// ── RAM Slider ───────────────────────────────────────────────
const ramSlider = document.getElementById('ram-slider');
const ramValue  = document.getElementById('ram-value');

function updateRam(val) {
  ramSlider.value = val;
  setText(ramValue, val);
}

ramSlider.addEventListener('input', () => {
  updateRam(ramSlider.value);
});

// Restore saved RAM setting
const savedRam = localStorage.getItem('ram_mb');
if (savedRam) { updateRam(savedRam); }

// RAM Presets
document.querySelectorAll('.ram-preset').forEach(btn => {
  btn.addEventListener('click', () => {
    updateRam(btn.dataset.val);
  });
});

// ── Game Directory ───────────────────────────────────────────
const gameDirInput = document.getElementById('game-dir-input');

function gameDirectoryError(path) {
  if (!path) return 'Укажите папку с игрой';
  return null;
}

function validateGameDirectory(path, showMessage = true) {
  const message = gameDirectoryError(path);
  gameDirInput.classList.toggle('input-error', Boolean(message));
  gameDirInput.setAttribute('aria-invalid', message ? 'true' : 'false');
  setAttr(gameDirInput, 'title', message || 'Папка, в которой хранятся файлы Minecraft');
  if (message && showMessage) {
    toast(message, 'error');
    gameDirInput.focus();
  }
  return !message;
}

async function initGameDir() {
  let saved = localStorage.getItem('game_dir');
  let isValid = false;

  if (saved) {
    try {
      isValid = await invoke('check_folder_exists', { path: saved });
    } catch (e) {
      isValid = false;
    }
  }

  if (isValid && saved) {
    gameDirInput.value = saved;
  } else {
    try {
      const defaultDir = await invoke('get_game_dir');
      gameDirInput.value = defaultDir;
      localStorage.setItem('game_dir', defaultDir);
    } catch (e) {
      console.error('Failed to get default game dir:', e);
    }
  }
  validateGameDirectory(gameDirInput.value.trim(), false);
  try {
    await invoke('remember_game_directory', { gameDir: localStorage.getItem('game_dir') });
  } catch (error) { console.warn('Unable to remember game folder for removal:', error); }
}


// Close the topmost launcher overlay with Escape. Individual components still
// handle Escape first when they have a nested popup (for example a select).
document.addEventListener('keydown', (event) => {
  if (event.key !== 'Escape' || event.defaultPrevented || event.repeat) return;

  const visibleOverlays = [...document.querySelectorAll('.modal-overlay:not(.hidden)')]
    .filter((overlay) => getComputedStyle(overlay).display !== 'none')
    .sort((a, b) => (parseInt(getComputedStyle(a).zIndex, 10) || 0) - (parseInt(getComputedStyle(b).zIndex, 10) || 0));
  const overlay = visibleOverlays.at(-1);
  if (!overlay) return;

  const closeControl = overlay.querySelector('.modal-close, #btn-confirm-cancel');
  if (closeControl instanceof HTMLElement) {
    event.preventDefault();
    closeControl.click();
  }
});


// Open game directory directly in Windows Explorer
document.getElementById('btn-open-dir').addEventListener('click', async () => {
  const gameDir = gameDirInput.value.trim();
  if (!validateGameDirectory(gameDir)) return;
  try {
    await invoke('open_game_folder', { gameDir });
  } catch (err) {
    toast(`Ошибка открытия папки: ${err}`, 'error');
  }
});

// Browse / pick a different game folder
const btnBrowseDir = document.getElementById('btn-browse-dir');
if (btnBrowseDir) {
  btnBrowseDir.addEventListener('click', async () => {
    try {
      const currentDir = gameDirInput.value.trim() || undefined;
      const selected = await invoke('pick_folder', { defaultPath: currentDir });
      if (selected) {
        gameDirInput.value = selected;
        if (!validateGameDirectory(selected)) return;
        toast('Изменения применяются после нажатия «Сохранить настройки».', 'info');
      }
    } catch (e) {
      toast('Ошибка выбора папки', 'error');
    }
  });
}

// ── Play Button & Process Tracking ───────────────────────────
const btnPlay   = document.getElementById('btn-play');
const playLabel = document.getElementById('play-label');

let isLaunching = false;
let launchStage = 'idle';
let runningGameCount = 0;

function updatePlayButtonDisplay() {
  if (isLaunching) return;
  if (runningGameCount > 0) {
    btnPlay.classList.add('is-running');
    setText(playLabel, runningGameCount > 1 ? `В ИГРЕ (${runningGameCount})` : 'В ИГРЕ');
    setAttr(btnPlay, 'title', 'Minecraft запущен. Нажмите, если хотите запустить ещё одну сессию.');
  } else {
    btnPlay.classList.remove('is-running');
    setAttr(btnPlay, 'title', '');
    setText(playLabel, isCurrentCombinationInstalled() ? 'ИГРАТЬ' : 'СКАЧАТЬ И ИГРАТЬ');
  }
}

// Listen to backend process events
listen('game-started', (event) => {
  if (event.payload && typeof event.payload.running_count === 'number') {
    runningGameCount = event.payload.running_count;
  } else {
    runningGameCount++;
  }
  updatePlayButtonDisplay();
});

listen('java-runtime-progress', (event) => {
  if (!isLaunching || launchStage === 'optifine-patch') return;
  const payload = event.payload || {};
  const percent = Number.isFinite(payload.percent) ? payload.percent : 0;
  setText(playLabel, payload.total > 0 ? `JAVA ${percent}%` : 'ПОДГОТОВКА JAVA...');
  setAttr(btnPlay, 'title', payload.file ? `Подготовка Java: ${payload.file}` : 'Подготовка Java');
});

listen('optifine-stage', (event) => {
  if (!isLaunching || launchStage !== 'optifine-download') return;
  if (event.payload?.stage === 'patching') {
    launchStage = 'optifine-patch';
    setText(playLabel, 'УСТАНОВКА OPTIFINE...');
    setAttr(btnPlay, 'title', 'Подготовка OptiFine');
  }
});

listen('game-exit', (event) => {
  if (event.payload && typeof event.payload.remaining_count === 'number') {
    runningGameCount = event.payload.remaining_count;
  } else {
    runningGameCount = Math.max(0, runningGameCount - 1);
  }
  updatePlayButtonDisplay();
  if (runningGameCount === 0 && event.payload?.success !== false) {
    toast('Сессия Minecraft завершена', 'info');
  }
});

// Sync running state on launcher startup
invoke('get_running_game_count').then((count) => {
  runningGameCount = count || 0;
  updatePlayButtonDisplay();
}).catch(() => {});

async function launchSelectedGame(serverOverride = null) {
  if (isLaunching) return;

  const account = getActiveAccount();
  if (!account) {
    toast('Выберите аккаунт для игры', 'error');
    document.getElementById('btn-switch-account').click();
    return;
  }

  const version = getSelectedVersion();
  if (!version) {
    toast('Выберите версию Minecraft', 'error');
    return;
  }
  // Capture the chosen pair before asynchronous checks and downloads.
  const loader = document.getElementById('loader-select').value;
  const fabricLoader = loader === 'fabric' ? getSelectedFabricLoader() : null;
  const forgeVersion = loader === 'forge' ? getSelectedForgeVersion() : null;
  const neoforgeVersion = loader === 'neoforge' ? getSelectedNeoForgeVersion() : null;
  const forgeOptiFine = loader === 'forgeoptifine' ? getSelectedForgeOptiFine() : null;
  const installed = getInstalledMap()[version.id] || {};

  const gameDir = localStorage.getItem('game_dir') || '';
  if (!validateGameDirectory(gameDir)) return;

  // Warning if Minecraft is already running
  let activeCount = runningGameCount;
  try {
    activeCount = await invoke('get_running_game_count');
    runningGameCount = activeCount;
  } catch (_) {}

  if (activeCount > 0) {
    const proceed = await showConfirm({
      title: 'Minecraft уже запущен',
      message: 'Сессия Minecraft уже активна в данный момент.<br><br>Запуск нескольких копий игры может сильно нагрузить систему и оперативную память (ОЗУ).<br><br><b>Вы уверены, что хотите запустить ещё одну копию игры?</b>',
      confirmText: 'Запустить ещё одну',
      cancelText: 'Отмена',
      danger: false,
    });
    if (!proceed) return;
  }

  const ramMb = parseInt(localStorage.getItem('ram_mb') || ramSlider.value, 10);

  isLaunching = true;
  launchStage = 'preparing';
  setText(playLabel, 'ЗАГРУЗКА...');
  btnPlay.disabled = true;

  try {
    // Only download if version or selected loader is not yet installed.
    // When installed, skip download so offline play works without internet connection!
    if (!installed[loader]) {
      if ((loader === 'fabric' && !fabricLoader) || (loader === 'forge' && !forgeVersion) || (loader === 'neoforge' && !neoforgeVersion) || (loader === 'forgeoptifine' && !forgeOptiFine)) {
        throw new Error('Дождись загрузки каталога совместимых сборок и выбери тип ещё раз');
      }
      if (loader === 'forgeoptifine') {
        await invoke('install_forge_optifine', { gameDir, versionId: version.id, versionUrl: version.url });
      } else if (loader !== 'optifine' || !installed.vanilla) {
        await invoke('download_version', {
          versionId: version.id,
          versionUrl: version.url,
          gameDir: gameDir,
          fabricLoader: fabricLoader,
          forgeVersion: forgeVersion,
          neoforgeVersion: neoforgeVersion,
        });
      }
      if (loader === 'optifine') {
        launchStage = 'optifine-download';
        setText(playLabel, 'СКАЧИВАНИЕ OPTIFINE...');
        await invoke('install_optifine', { gameDir, versionId: version.id });
      }

      // Refresh installed status immediately
      await refreshInstalledVersions();
    }

    // Launch the game
    launchStage = 'game';
    setText(playLabel, 'ЗАПУСК...');
    document.getElementById('progress-area').classList.add('hidden');
    onGameLaunchStarted(version.id, loader);

    await invoke('launch_game', {
      versionId: version.id,
      gameDir: gameDir,
      account: account,
      ramMb: ramMb,
      extraJvmArgs: localStorage.getItem('extra_jvm_args') || '',
      loader: loader,
      server: serverOverride ?? (localStorage.getItem('quick_server')?.trim() || null),
      isolateMods: localStorage.getItem('isolate_mods') !== 'false',
      launcherBehavior: localStorage.getItem('launcher_behavior') || 'hide_restore',
    });

    toast(`Minecraft ${version.id} запущен!`, 'success');

  } catch (err) {
    toast(`Ошибка: ${err}`, 'error');
  } finally {
    isLaunching = false;
    launchStage = 'idle';
    btnPlay.disabled = false;
    updatePlayButtonDisplay();
    setTimeout(() => {
      document.getElementById('progress-area').classList.add('hidden');
    }, 2000);
  }
}

btnPlay.addEventListener('click', () => launchSelectedGame());

// ── Background Canvas Particles (Enderman Void Sparkles) ──────
function initParticles() {
  const canvas = document.getElementById('bg-canvas');
  if (!canvas) return;
  const ctx = canvas.getContext('2d');
  let W = canvas.width  = canvas.offsetWidth;
  let H = canvas.height = canvas.offsetHeight;

  window.addEventListener('resize', () => {
    W = canvas.width  = canvas.offsetWidth;
    H = canvas.height = canvas.offsetHeight;
  });

  const PARTICLE_COUNT = 55;
  const colors = [
    [217, 70, 239],  // Classic Enderman Magenta
    [240, 171, 252], // Bright Amethyst Sparkle
    [168, 85, 247],  // Deep Void Violet
    [192, 38, 211],  // Rich Crystal Purple
  ];

  const particles = Array.from({ length: PARTICLE_COUNT }, () => ({
    x: Math.random() * W,
    y: Math.random() * H,
    size: Math.random() * 2.8 + 1.2,
    vx: (Math.random() - 0.5) * 0.4,
    vy: -(Math.random() * 0.6 + 0.15), // Upward drift like Minecraft Enderman particles
    alpha: Math.random() * 0.5 + 0.2,
    alphaSpeed: (Math.random() * 0.01 + 0.005) * (Math.random() > 0.5 ? 1 : -1),
    color: colors[Math.floor(Math.random() * colors.length)],
    shape: Math.random() > 0.45 ? 'square' : 'circle', // Pixel cubes + soft glowing embers
  }));

  function draw() {
    ctx.clearRect(0, 0, W, H);

    for (const p of particles) {
      p.alpha += p.alphaSpeed;
      if (p.alpha > 0.75 || p.alpha < 0.15) {
        p.alphaSpeed = -p.alphaSpeed;
      }

      ctx.save();
      ctx.shadowColor = `rgba(${p.color[0]}, ${p.color[1]}, ${p.color[2]}, 0.8)`;
      ctx.shadowBlur = p.size * 3;
      ctx.fillStyle = `rgba(${p.color[0]}, ${p.color[1]}, ${p.color[2]}, ${p.alpha})`;

      if (p.shape === 'square') {
        // Minecraft-style square particles
        ctx.fillRect(p.x, p.y, p.size, p.size);
      } else {
        ctx.beginPath();
        ctx.arc(p.x, p.y, p.size / 2, 0, Math.PI * 2);
        ctx.fill();
      }
      ctx.restore();

      p.x += p.vx;
      p.y += p.vy;

      if (p.x < -10) p.x = W + 10;
      if (p.x > W + 10) p.x = -10;
      if (p.y < -10) {
        p.y = H + 10;
        p.x = Math.random() * W;
      }
    }
    requestAnimationFrame(draw);
  }
  draw();
}

// ── RAM Max from System ──────────────────────────────────────
async function initRamMax() {
  try {
      const totalMb = await invoke('get_system_ram_mb');
      const maxAlloc = Math.min(totalMb, 32768);
      // Safer default: 25% of RAM, capped at 4GB (Vanilla Minecraft doesn't need 8GB, which causes OOM on loaded systems)
      const recommended = Math.floor(Math.min(totalMb * 0.25, 4096) / 256) * 256;
      ramSlider.max = maxAlloc;
    if (!localStorage.getItem('ram_mb')) {
      ramSlider.value = recommended;
      setText(ramValue, recommended);
      localStorage.setItem('ram_mb', recommended);
    }
  } catch (_) {}
}

// ── Boot ─────────────────────────────────────────────────────
async function boot() {
  initI18n();
  const platform = await initPlatform();
  initCustomSelects();
  await initDownloadProxy();
  await initThemes();
  initSeasonalWeather();
  await initGameDir();
  await initRamMax();
  initDownload();
  initSettings();
  initLauncherUpdates({ supported: platform.installerUpdates, version: platform.version });
  await initLogs();
  await initAccounts();
  initSkinManager();
  await loadActiveAccountSkin();
  await initVersions();
  initRooms({ onPlay: launchSelectedGame, supported: platform.roomsSupported });
  initModsManager();
  await updateAllContentCounts();
}

boot().catch(console.error);
