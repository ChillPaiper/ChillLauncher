import { setText } from './i18n.js';
/**
 * CraftLauncher — Skins Module
 * Handles skin preview, model selection (classic/slim), upload, export, and reset.
 */

const { invoke } = window.__TAURI__.core;
import { toast } from './toast.js';
import { getActiveAccount, loadAccounts, refreshActiveAccountAvatar } from './accounts.js';

// Elements
const modalSkin = document.getElementById('modal-skin');
const btnCloseSkin = document.getElementById('modal-skin-close');
const btnSkinSidebar = document.getElementById('btn-skin-manager');
const sidebarSkinBadge = document.getElementById('sidebar-skin-badge');

const skinCanvas = document.getElementById('skin-preview-canvas');
const skinPreviewLoading = document.getElementById('skin-preview-loading');
const skinStatusText = document.getElementById('skin-status-text');

const skinAccName = document.getElementById('skin-acc-name');
const skinAccBadge = document.getElementById('skin-acc-badge');

const btnModelClassic = document.getElementById('skin-model-classic');
const btnModelSlim = document.getElementById('skin-model-slim');

const btnSkinUpload = document.getElementById('btn-skin-upload');
const btnSkinExport = document.getElementById('btn-skin-export');
const btnSkinReset = document.getElementById('btn-skin-reset');

let currentSkinData = null; // { data_url, model, width, height, has_custom_skin }
let currentModel = 'classic';
let cachedImageObj = null;
let cachedFor = null;       // the account whose skin cachedImageObj holds
let skinRequest = 0;        // only the newest request may show its skin
let retryTimer = 0;
const RETRY_MS = [5000, 15000, 45000];

// ── Default skins: classic Steve and slim Alex ───────────────
// Accounts without a skin of their own show these, matching the chosen body type.
const DEFAULT_SKINS = { classic: 'assets/skins/steve.png', slim: 'assets/skins/alex.png' };
const defaultSkinImages = {};

function defaultSkin(model) {
  const key = model === 'slim' ? 'slim' : 'classic';
  if (!defaultSkinImages[key]) {
    const img = new Image();
    img.onload = () => { if (!cachedImageObj) renderPreview(); };
    img.src = DEFAULT_SKINS[key];
    defaultSkinImages[key] = img;
  }
  return defaultSkinImages[key];
}

// ── Draw Skin Front from Image Object ────────────────────────
export function drawSkinFront(ctx, img, model = 'classic', targetWidth = 128, targetHeight = 256) {
  ctx.clearRect(0, 0, targetWidth, targetHeight);
  ctx.imageSmoothingEnabled = false;

  const scale = targetWidth / 16;
  const isSlim = model === 'slim';
  const armW = isSlim ? 3 : 4;
  const armPxW = armW * scale;
  const is64x32 = (img.naturalHeight === 32 || img.height === 32);
  const uv = (img.naturalWidth || 64) / 64;

  // 1. Head (8x8)
  const headX = 4 * scale;
  const headY = 0;
  const headSize = 8 * scale;
  ctx.drawImage(img, 8 * uv, 8 * uv, 8 * uv, 8 * uv, headX, headY, headSize, headSize);
  ctx.drawImage(img, 40 * uv, 8 * uv, 8 * uv, 8 * uv, headX, headY, headSize, headSize);

  // 2. Torso (8x12)
  const torsoX = 4 * scale;
  const torsoY = 8 * scale;
  const torsoW = 8 * scale;
  const torsoH = 12 * scale;
  ctx.drawImage(img, 20 * uv, 20 * uv, 8 * uv, 12 * uv, torsoX, torsoY, torsoW, torsoH);
  if (!is64x32) {
    ctx.drawImage(img, 20 * uv, 36 * uv, 8 * uv, 12 * uv, torsoX, torsoY, torsoW, torsoH);
  }

  // 3. Right Arm (player's right -> screen's left)
  const rArmX = (4 - armW) * scale;
  const rArmY = 8 * scale;
  const rArmH = 12 * scale;
  ctx.drawImage(img, 44 * uv, 20 * uv, armW * uv, 12 * uv, rArmX, rArmY, armPxW, rArmH);
  if (!is64x32) {
    ctx.drawImage(img, 44 * uv, 36 * uv, armW * uv, 12 * uv, rArmX, rArmY, armPxW, rArmH);
  }

  // 4. Left Arm (player's left -> screen's right)
  const lArmX = 12 * scale;
  const lArmY = 8 * scale;
  const lArmH = 12 * scale;
  if (!is64x32) {
    ctx.drawImage(img, 36 * uv, 52 * uv, armW * uv, 12 * uv, lArmX, lArmY, armPxW, lArmH);
    ctx.drawImage(img, 52 * uv, 52 * uv, armW * uv, 12 * uv, lArmX, lArmY, armPxW, lArmH);
  } else {
    // 64x32: mirror right arm
    ctx.save();
    ctx.scale(-1, 1);
    ctx.drawImage(img, 44 * uv, 20 * uv, armW * uv, 12 * uv, -(lArmX + armPxW), lArmY, armPxW, lArmH);
    ctx.restore();
  }

  // 5. Right Leg (player's right -> screen's left)
  const rLegX = 4 * scale;
  const rLegY = 20 * scale;
  const rLegW = 4 * scale;
  const rLegH = 12 * scale;
  ctx.drawImage(img, 4 * uv, 20 * uv, 4 * uv, 12 * uv, rLegX, rLegY, rLegW, rLegH);
  if (!is64x32) {
    ctx.drawImage(img, 4 * uv, 36 * uv, 4 * uv, 12 * uv, rLegX, rLegY, rLegW, rLegH);
  }

  // 6. Left Leg (player's left -> screen's right)
  const lLegX = 8 * scale;
  const lLegY = 20 * scale;
  const lLegW = 4 * scale;
  const lLegH = 12 * scale;
  if (!is64x32) {
    ctx.drawImage(img, 20 * uv, 52 * uv, 4 * uv, 12 * uv, lLegX, lLegY, lLegW, lLegH);
    ctx.drawImage(img, 4 * uv, 52 * uv, 4 * uv, 12 * uv, lLegX, lLegY, lLegW, lLegH);
  } else {
    // 64x32: mirror right leg
    ctx.save();
    ctx.scale(-1, 1);
    ctx.drawImage(img, 4 * uv, 20 * uv, 4 * uv, 12 * uv, -(lLegX + lLegW), lLegY, lLegW, lLegH);
    ctx.restore();
  }
}

// ── Extract 2D Head Data URL from Image ───────────────────────
export function extractHeadDataUrl(img, size = 32) {
  const canvas = document.createElement('canvas');
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext('2d');
  ctx.imageSmoothingEnabled = false;

  const uv = (img.naturalWidth || 64) / 64;
  // Base head (8x8 at 8,8)
  ctx.drawImage(img, 8 * uv, 8 * uv, 8 * uv, 8 * uv, 0, 0, size, size);
  // Outer head (8x8 at 40,8)
  ctx.drawImage(img, 40 * uv, 8 * uv, 8 * uv, 8 * uv, 0, 0, size, size);

  return canvas.toDataURL();
}

// ── 3D preview (skinview3d), with the flat canvas as fallback ─
const skinViewerHost = document.getElementById('skin-viewer');
const animationButtons = document.querySelectorAll('#skin-animation [data-animation]');
const ANIMATION_KEY = 'skin_animation';
let viewer = null;
let viewerFailed = false;

function currentAnimationName() {
  const saved = localStorage.getItem(ANIMATION_KEY);
  return ['idle', 'walk', 'none'].includes(saved) ? saved : 'idle';
}

function applyAnimation(name) {
  animationButtons.forEach(button => button.classList.toggle('active', button.dataset.animation === name));
  if (!viewer) return;
  const lib = window.skinview3d;
  viewer.animation = name === 'walk' ? new lib.WalkingAnimation()
    : name === 'idle' ? new lib.IdleAnimation() : null;
}

function ensureViewer() {
  if (viewer || viewerFailed) return viewer;
  const lib = window.skinview3d;
  try {
    if (!lib || !skinViewerHost) throw new Error('skinview3d is not loaded');
    const canvas = document.createElement('canvas');
    skinViewerHost.appendChild(canvas);
    viewer = new lib.SkinViewer({
      canvas,
      width: skinViewerHost.clientWidth || 400,
      height: skinViewerHost.clientHeight || 500,
    });
    viewer.fov = 50;
    viewer.zoom = 0.78;
    viewer.controls.enablePan = false;
    viewer.controls.enableZoom = true;
    viewer.playerWrapper.rotation.y = -0.45;
    new ResizeObserver(() => {
      const { clientWidth: width, clientHeight: height } = skinViewerHost;
      if (width && height) viewer.setSize(width, height);
    }).observe(skinViewerHost);
    applyAnimation(currentAnimationName());
  } catch (error) {
    console.warn('3D skin preview is unavailable, using the flat preview:', error);
    viewerFailed = true;
    viewer = null;
    skinViewerHost?.replaceChildren();
    skinViewerHost?.classList.add('hidden');
    skinCanvas?.classList.remove('hidden');
    document.querySelector('.skin-stage-hint')?.classList.add('hidden');
    document.querySelector('.skin-pose')?.classList.add('hidden');
  }
  return viewer;
}

// Tells the home screen which skin and body type to show, so both views always match.
function publishSkin(image, model) {
  window.dispatchEvent(new CustomEvent('chill-skin', { detail: { image, model } }));
}

function renderPreview() {
  const source = cachedImageObj || defaultSkin(currentModel);
  const ready = source.complete && source.naturalWidth > 0;
  if (ready) publishSkin(source, currentModel);
  // The WebGL context is created on first open, not at startup.
  if (!viewer && !viewerFailed && modalSkin?.classList.contains('hidden')) return;
  if (!ready) return; // the default skin's onload renders again
  if (ensureViewer()) {
    const model = currentModel === 'slim' ? 'slim' : 'default';
    try {
      viewer.loadSkin(source, { model });
    } catch (error) {
      console.warn('Skin texture rejected by the 3D preview:', error);
      viewer.loadSkin(defaultSkin(currentModel), { model });
    }
    return;
  }
  if (!skinCanvas) return;
  drawSkinFront(skinCanvas.getContext('2d'), source, currentModel, skinCanvas.width, skinCanvas.height);
}

// ── Load skin for active account ──────────────────────────────
// Requests can overlap (accounts switched quickly), so an older answer never replaces a newer one.
// When the skin service fails, the skin already shown for this account stays; without one the
// default stands in and the request is tried again a little later.
export async function loadActiveAccountSkin(attempt = 0) {
  clearTimeout(retryTimer);
  const request = ++skinRequest;
  const acc = getActiveAccount();
  if (!acc) {
    currentSkinData = null;
    cachedImageObj = null;
    cachedFor = null;
    renderPreview();
    if (sidebarSkinBadge) {
      setText(sidebarSkinBadge, 'Steve');
      sidebarSkinBadge.className = 'rail-count';
    }
    return;
  }

  try {
    const skinInfo = await invoke('get_account_skin', { uuid: acc.uuid });
    if (request !== skinRequest) return;
    if (skinInfo && skinInfo.data_url) {
      currentSkinData = skinInfo;
      currentModel = skinInfo.skin_model || 'classic';
      const hasCustomSkin = skinInfo.has_custom_skin === true;

      const img = new Image();
      img.onload = () => {
        if (request !== skinRequest) return;
        cachedImageObj = img;
        cachedFor = acc.uuid;
        renderPreview();
        updateUI(hasCustomSkin);
      };
      img.src = skinInfo.data_url;

      if (sidebarSkinBadge) {
        setText(sidebarSkinBadge, hasCustomSkin
          ? 'Свой'
          : (skinInfo.skin_source === 'elyby' ? 'Ely.by' : 'Mojang'));
        sidebarSkinBadge.className = 'rail-count';
      }
    } else {
      currentSkinData = null;
      cachedImageObj = null;
      cachedFor = null;
      currentModel = acc.skin_model || 'classic';
      renderPreview();
      updateUI(false);

      if (sidebarSkinBadge) {
        if (acc.type === 'microsoft') {
          setText(sidebarSkinBadge, 'Mojang');
          sidebarSkinBadge.className = 'rail-count';
        } else if (acc.type === 'elyby') {
          setText(sidebarSkinBadge, 'Ely.by');
          sidebarSkinBadge.className = 'rail-count';
        } else {
          setText(sidebarSkinBadge, 'Steve');
          sidebarSkinBadge.className = 'rail-count';
        }
      }
    }
  } catch (e) {
    if (request !== skinRequest) return;
    console.warn('Failed to load skin for account:', e);
    if (cachedFor !== acc.uuid) {
      currentSkinData = null;
      cachedImageObj = null;
      cachedFor = null;
      currentModel = acc.skin_model || 'classic';
      renderPreview();
      updateUI(false);
    }
    if (attempt < RETRY_MS.length) {
      retryTimer = setTimeout(() => {
        if (getActiveAccount()?.uuid === acc.uuid) loadActiveAccountSkin(attempt + 1);
      }, RETRY_MS[attempt]);
    }
  }
}

function updateUI(hasCustom) {
  const acc = getActiveAccount();
  if (skinAccName && acc) setText(skinAccName, acc.username, false);
  if (skinAccBadge && acc) {
    const typeLabel = { microsoft: 'Microsoft', offline: 'Offline', elyby: 'Ely.by' }[acc.type] || acc.type;
    setText(skinAccBadge, typeLabel);
    skinAccBadge.className = `account-type type-${acc.type}`;
  }

  // Model buttons
  if (btnModelClassic && btnModelSlim) {
    if (currentModel === 'slim') {
      btnModelSlim.classList.add('active');
      btnModelClassic.classList.remove('active');
    } else {
      btnModelClassic.classList.add('active');
      btnModelSlim.classList.remove('active');
    }
  }

  // Status text
  if (skinStatusText) {
    if (hasCustom) {
      const res = currentSkinData ? `${currentSkinData.width}x${currentSkinData.height}` : '64x64';
      setText(skinStatusText, `Установлен собственный скин (${res})`);
      skinStatusText.className = 'skin-status active';
    } else if (acc && acc.type === 'microsoft') {
      setText(skinStatusText, 'Официальный скин Microsoft / Mojang');
      skinStatusText.className = 'skin-status';
    } else if (acc && acc.type === 'elyby') {
      setText(skinStatusText, 'Официальный скин Ely.by');
      skinStatusText.className = 'skin-status';
    } else {
      setText(skinStatusText, 'Оригинальный скин (Steve)');
      skinStatusText.className = 'skin-status';
    }
  }

  // Reset button state
  if (btnSkinReset) {
    btnSkinReset.disabled = !hasCustom;
  }
  if (btnSkinExport) {
    btnSkinExport.disabled = !hasCustom;
  }
}

// ── Open / Close Skin Modal ───────────────────────────────────
export async function openSkinModal() {
  const acc = getActiveAccount();
  if (!acc) {
    toast('Сначала выберите или создайте аккаунт', 'error');
    return;
  }

  modalSkin.classList.remove('hidden');
  if (ensureViewer()) viewer.renderPaused = false;
  await loadActiveAccountSkin();
}

export function closeSkinModal() {
  modalSkin.classList.add('hidden');
  if (viewer) viewer.renderPaused = true;
}

// ── Event Handlers ────────────────────────────────────────────
export function initSkinManager() {
  if (btnSkinSidebar) {
    btnSkinSidebar.addEventListener('click', openSkinModal);
  }
  if (btnCloseSkin) {
    btnCloseSkin.addEventListener('click', closeSkinModal);
  }
  if (modalSkin) {
    modalSkin.addEventListener('click', (e) => {
      if (e.target === modalSkin) closeSkinModal();
    });
  }

  // Active avatar click opens skin modal directly
  const activeAvatar = document.getElementById('active-avatar');
  if (activeAvatar) {
    activeAvatar.addEventListener('click', (e) => {
      e.stopPropagation();
      openSkinModal();
    });
    activeAvatar.addEventListener('keydown', (e) => {
      if (!['Enter', ' '].includes(e.key)) return;
      e.preventDefault();
      e.stopPropagation();
      openSkinModal();
    });
  }

  animationButtons.forEach(button => {
    button.addEventListener('click', () => {
      localStorage.setItem(ANIMATION_KEY, button.dataset.animation);
      applyAnimation(button.dataset.animation);
    });
  });

  // Automatically sync when active account changes
  window.addEventListener('account-changed', () => {
    loadActiveAccountSkin();
  });

  // Model switch: Classic
  if (btnModelClassic) {
    btnModelClassic.addEventListener('click', async () => {
      currentModel = 'classic';
      btnModelClassic.classList.add('active');
      btnModelSlim.classList.remove('active');
      renderPreview();

      const acc = getActiveAccount();
      if (acc) {
        try {
          await invoke('set_account_skin_model', { uuid: acc.uuid, model: 'classic' });
          if (currentSkinData) currentSkinData.skin_model = 'classic';
          acc.skin_model = 'classic';
          await loadAccounts();
          toast('Выбрана классическая модель Steve (4px)', 'info');
        } catch (e) {
          console.warn('Failed to persist skin model:', e);
        }
      }
    });
  }

  // Model switch: Slim
  if (btnModelSlim) {
    btnModelSlim.addEventListener('click', async () => {
      currentModel = 'slim';
      btnModelSlim.classList.add('active');
      btnModelClassic.classList.remove('active');
      renderPreview();

      const acc = getActiveAccount();
      if (acc) {
        try {
          await invoke('set_account_skin_model', { uuid: acc.uuid, model: 'slim' });
          if (currentSkinData) currentSkinData.skin_model = 'slim';
          acc.skin_model = 'slim';
          await loadAccounts();
          toast('Выбрана тонкая модель Alex (3px)', 'info');
        } catch (e) {
          console.warn('Failed to persist skin model:', e);
        }
      }
    });
  }

  // Upload Skin Button
  if (btnSkinUpload) {
    btnSkinUpload.addEventListener('click', async () => {
      const acc = getActiveAccount();
      if (!acc) {
        toast('Аккаунт не выбран', 'error');
        return;
      }

      try {
        const filePath = await invoke('select_skin_file');
        if (!filePath) return; // User cancelled

        if (skinPreviewLoading) skinPreviewLoading.classList.remove('hidden');

        const saved = await invoke('save_account_skin', {
          uuid: acc.uuid,
          skinPath: filePath,
          model: currentModel,
        });

        if (skinPreviewLoading) skinPreviewLoading.classList.add('hidden');

        currentSkinData = saved;
        currentModel = saved.skin_model || currentModel;
        skinRequest += 1;   // a slower request for the old skin must not replace the new one
        clearTimeout(retryTimer);

        const img = new Image();
        img.onload = async () => {
          cachedImageObj = img;
          cachedFor = acc.uuid;
          renderPreview();
          updateUI(true);
          await loadAccounts();
          refreshActiveAccountAvatar();
          toast('Скин успешно установлен!', 'success');
        };
        img.src = saved.data_url;
      } catch (err) {
        if (skinPreviewLoading) skinPreviewLoading.classList.add('hidden');
        toast('Ошибка загрузки скина: ' + err, 'error');
      }
    });
  }

  // Export Skin Button
  if (btnSkinExport) {
    btnSkinExport.addEventListener('click', async () => {
      const acc = getActiveAccount();
      if (!acc) return;

      try {
        const savedPath = await invoke('export_account_skin', { uuid: acc.uuid });
        if (savedPath) {
          toast(`Скин экспортирован в: ${savedPath}`, 'success');
        }
      } catch (err) {
        toast('Ошибка экспорта: ' + err, 'error');
      }
    });
  }

  // Reset Skin Button
  if (btnSkinReset) {
    btnSkinReset.addEventListener('click', async () => {
      const acc = getActiveAccount();
      if (!acc) return;

      try {
        await invoke('delete_account_skin', { uuid: acc.uuid });
        await loadAccounts();
        // The account's own Microsoft or Ely.by skin comes back in place of the custom one.
        cachedImageObj = null;
        cachedFor = null;
        await loadActiveAccountSkin();
        refreshActiveAccountAvatar();
        toast('Скин сброшен на стандартный', 'info');
      } catch (err) {
        toast('Ошибка сброса скина: ' + err, 'error');
      }
    });
  }
}
