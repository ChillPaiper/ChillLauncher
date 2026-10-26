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

// ── Default Steve Fallback Drawing ───────────────────────────
function drawDefaultSteve(ctx, model = 'classic', targetWidth = 128, targetHeight = 256) {
  ctx.clearRect(0, 0, targetWidth, targetHeight);
  ctx.imageSmoothingEnabled = false;

  const scale = targetWidth / 16;
  const isSlim = model === 'slim';
  const armW = isSlim ? 3 : 4;
  const armPxW = armW * scale;

  // Head (8x8)
  const headX = 4 * scale;
  const headY = 0;
  const headSize = 8 * scale;
  // Hair & face base
  ctx.fillStyle = '#b87b5c';
  ctx.fillRect(headX, headY, headSize, headSize);
  // Hair top and bangs
  ctx.fillStyle = '#271b11';
  ctx.fillRect(headX, headY, headSize, 2 * scale);
  ctx.fillRect(headX, headY, 1 * scale, 4 * scale);
  ctx.fillRect(headX + 7 * scale, headY, 1 * scale, 4 * scale);
  // Eyes
  ctx.fillStyle = '#ffffff';
  ctx.fillRect(headX + 1 * scale, headY + 4 * scale, 2 * scale, 1 * scale);
  ctx.fillRect(headX + 5 * scale, headY + 4 * scale, 2 * scale, 1 * scale);
  ctx.fillStyle = '#2c3770';
  ctx.fillRect(headX + 2 * scale, headY + 4 * scale, 1 * scale, 1 * scale);
  ctx.fillRect(headX + 5 * scale, headY + 4 * scale, 1 * scale, 1 * scale);
  // Nose
  ctx.fillStyle = '#9b6348';
  ctx.fillRect(headX + 3 * scale, headY + 5 * scale, 2 * scale, 1 * scale);
  // Mouth / Beard
  ctx.fillStyle = '#59301f';
  ctx.fillRect(headX + 2 * scale, headY + 6 * scale, 4 * scale, 1 * scale);
  ctx.fillRect(headX + 3 * scale, headY + 7 * scale, 2 * scale, 1 * scale);

  // Torso (8x12) - Cyan shirt
  const torsoX = 4 * scale;
  const torsoY = 8 * scale;
  ctx.fillStyle = '#00a8a8';
  ctx.fillRect(torsoX, torsoY, 8 * scale, 12 * scale);
  // Neck cut
  ctx.fillStyle = '#b87b5c';
  ctx.fillRect(torsoX + 3 * scale, torsoY, 2 * scale, 2 * scale);

  // Arms (Cyan sleeves + skin)
  // Right Arm (screen left)
  const rArmX = (4 - armW) * scale;
  const rArmY = 8 * scale;
  ctx.fillStyle = '#00a8a8';
  ctx.fillRect(rArmX, rArmY, armPxW, 3 * scale);
  ctx.fillStyle = '#b87b5c';
  ctx.fillRect(rArmX, rArmY + 3 * scale, armPxW, 9 * scale);

  // Left Arm (screen right)
  const lArmX = 12 * scale;
  const lArmY = 8 * scale;
  ctx.fillStyle = '#00a8a8';
  ctx.fillRect(lArmX, lArmY, armPxW, 3 * scale);
  ctx.fillStyle = '#b87b5c';
  ctx.fillRect(lArmX, lArmY + 3 * scale, armPxW, 9 * scale);

  // Legs (Jeans + Shoes)
  // Right Leg
  const rLegX = 4 * scale;
  const rLegY = 20 * scale;
  ctx.fillStyle = '#2c3577';
  ctx.fillRect(rLegX, rLegY, 4 * scale, 10 * scale);
  ctx.fillStyle = '#4c4c4c';
  ctx.fillRect(rLegX, rLegY + 10 * scale, 4 * scale, 2 * scale);

  // Left Leg
  const lLegX = 8 * scale;
  const lLegY = 20 * scale;
  ctx.fillStyle = '#27306e';
  ctx.fillRect(lLegX, lLegY, 4 * scale, 10 * scale);
  ctx.fillStyle = '#444444';
  ctx.fillRect(lLegX, lLegY + 10 * scale, 4 * scale, 2 * scale);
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

// ── Default Steve texture for the 3D viewer ──────────────────
// A plain 64×64 skin in the standard UV layout, with the same colours as
// drawDefaultSteve, so offline accounts without a skin still get a model.
function makeDefaultSkinTexture() {
  const canvas = document.createElement('canvas');
  canvas.width = 64;
  canvas.height = 64;
  const ctx = canvas.getContext('2d');
  const fill = (color, x, y, w, h) => { ctx.fillStyle = color; ctx.fillRect(x, y, w, h); };
  // Head: skin, hair on top, back and the upper rows of every side.
  fill('#b87b5c', 0, 0, 32, 16);
  fill('#271b11', 8, 0, 8, 8);
  fill('#271b11', 0, 8, 32, 2);
  fill('#271b11', 24, 8, 8, 8);
  fill('#271b11', 8, 10, 1, 2); fill('#271b11', 15, 10, 1, 2);
  fill('#ffffff', 9, 12, 2, 1); fill('#ffffff', 13, 12, 2, 1);
  fill('#2c3770', 10, 12, 1, 1); fill('#2c3770', 13, 12, 1, 1);
  fill('#9b6348', 11, 13, 2, 1);
  fill('#59301f', 10, 14, 4, 1); fill('#59301f', 11, 15, 2, 1);
  // Body, arms (sleeve then skin) and legs (jeans then shoes).
  fill('#00a8a8', 16, 16, 24, 16);
  for (const [x, y] of [[40, 16], [32, 48]]) {
    fill('#b87b5c', x, y, 16, 16);
    fill('#00a8a8', x + 4, y, 4, 4);
    fill('#00a8a8', x, y + 4, 16, 3);
  }
  for (const [x, y] of [[0, 16], [16, 48]]) {
    fill('#2c3577', x, y, 16, 16);
    fill('#444444', x + 8, y, 4, 4);
    fill('#444444', x, y + 14, 16, 2);
  }
  return canvas;
}

// ── 3D preview (skinview3d), with the flat canvas as fallback ─
const skinViewerHost = document.getElementById('skin-viewer');
const animationButtons = document.querySelectorAll('#skin-animation [data-animation]');
const ANIMATION_KEY = 'skin_animation';
let viewer = null;
let viewerFailed = false;
let defaultSkinTexture = null;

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

function renderPreview() {
  // The WebGL context is created on first open, not at startup.
  if (!viewer && !viewerFailed && modalSkin?.classList.contains('hidden')) return;
  if (ensureViewer()) {
    const model = currentModel === 'slim' ? 'slim' : 'default';
    const source = cachedImageObj || (defaultSkinTexture ||= makeDefaultSkinTexture());
    try {
      viewer.loadSkin(source, { model });
      return;
    } catch (error) {
      console.warn('Skin texture rejected by the 3D preview:', error);
      viewer.loadSkin(defaultSkinTexture ||= makeDefaultSkinTexture(), { model });
      return;
    }
  }
  if (!skinCanvas) return;
  const ctx = skinCanvas.getContext('2d');
  if (cachedImageObj) {
    drawSkinFront(ctx, cachedImageObj, currentModel, skinCanvas.width, skinCanvas.height);
  } else {
    drawDefaultSteve(ctx, currentModel, skinCanvas.width, skinCanvas.height);
  }
}

// ── Load skin for active account ──────────────────────────────
export async function loadActiveAccountSkin() {
  const acc = getActiveAccount();
  if (!acc) {
    if (sidebarSkinBadge) {
      setText(sidebarSkinBadge, 'Steve');
      sidebarSkinBadge.className = 'rail-count';
    }
    return;
  }

  try {
    const skinInfo = await invoke('get_account_skin', { uuid: acc.uuid });
    if (skinInfo && skinInfo.data_url) {
      currentSkinData = skinInfo;
      currentModel = skinInfo.skin_model || 'classic';
      const hasCustomSkin = skinInfo.has_custom_skin === true;

      const img = new Image();
      img.onload = () => {
        cachedImageObj = img;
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
    console.warn('Failed to load skin for account:', e);
    currentSkinData = null;
    cachedImageObj = null;
    renderPreview();
    updateUI(false);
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

        const img = new Image();
        img.onload = async () => {
          cachedImageObj = img;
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
        currentSkinData = null;
        cachedImageObj = null;
        renderPreview();
        updateUI(false);
        await loadAccounts();
        refreshActiveAccountAvatar();
        toast('Скин сброшен на стандартный', 'info');
      } catch (err) {
        toast('Ошибка сброса скина: ' + err, 'error');
      }
    });
  }
}
