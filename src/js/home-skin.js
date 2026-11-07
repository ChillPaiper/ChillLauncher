// The home picture: the active account's skin in 3D, drawn in the home's right column.
//
// This is the file to replace when you want something else there, for example a clock or a logo
// instead of the character. home.js only calls initSkin(side). Everything else in the launcher
// only sends the 'chill-skin' event (skins.js), so keep the event and the markup it uses.
//
// The view draws only while the player turns it (at the display's full rate, like the Skin page)
// and for a moment after, or while home-motion.js moves the model. The rest of the time it costs
// nothing, even on integrated graphics.

import { createMotion } from './home-motion.js';

// Seconds between idle clips, from the appearance settings: 0 (off), 15, 30 or 60.
const MOTION_STEPS = [0, 15, 30, 60];

let viewer = null;
let viewerFailed = false;
let motion = null;
let greeted = false;
let settle = 0;

function readMotion() {
  const saved = localStorage.getItem('skin_motion');
  const seconds = saved === null ? 15 : Number(saved);
  return MOTION_STEPS.includes(seconds) ? seconds : 15;
}

function drawFor(ms) {
  if (!viewer) return;
  clearTimeout(settle);
  viewer.renderPaused = false;
  if (ms) settle = setTimeout(() => { viewer.renderPaused = true; }, ms);
}

function ensureViewer(side) {
  if (viewer || viewerFailed) return viewer;
  const lib = window.skinview3d;
  const host = side.querySelector('.player-view');
  try {
    if (!lib || !host) throw new Error('skinview3d is not loaded');
    const canvas = document.createElement('canvas');
    host.append(canvas);
    viewer = new lib.SkinViewer({ canvas, width: host.clientWidth || 300, height: host.clientHeight || 400 });
    viewer.renderPaused = true;
    viewer.fov = 38;
    viewer.zoom = 0.86;
    viewer.controls.enablePan = false;
    viewer.controls.enableZoom = false;
    viewer.playerWrapper.rotation.y = -0.5;
    viewer.playerWrapper.position.y = -1.5;
    viewer.cameraLight.intensity = 0.9;
    viewer.animation = null;

    // Pages lie over the home stage, so home counts as visible while none is open and the
    // character is shown (it is hidden when switched off or replaced by a custom home page).
    motion = createMotion(viewer, {
      canvas,
      isVisible: () => host.offsetParent !== null && !document.querySelector('.modal-overlay.page:not(.hidden)'),
    });
    motion.configure(readMotion());
    fetch('assets/home-animations.json').then(response => response.json()).then(data => motion.load(data))
      .catch(error => console.warn('Home animations are unavailable:', error));

    canvas.addEventListener('pointerdown', () => drawFor(0));
    window.addEventListener('pointerup', () => { if (!viewer.renderPaused) drawFor(1200); });
    window.addEventListener('pointercancel', () => { if (!viewer.renderPaused) drawFor(1200); });
    new ResizeObserver(() => {
      const { clientWidth: width, clientHeight: height } = host;
      if (!width || !height) return;
      viewer.setSize(width, height);
      viewer.render();
    }).observe(host);
  } catch (error) {
    console.warn('Home 3D skin is unavailable:', error);
    viewerFailed = true;
    viewer = null;
    side.classList.add('no-player');
  }
  return viewer;
}

function showSkin(side, { image, model }) {
  if (!ensureViewer(side)) return;
  try {
    viewer.loadSkin(image, { model: model === 'slim' ? 'slim' : 'default' });
    viewer.render();
    if (!greeted) {
      greeted = true;
      motion.greet();
    }
  } catch (error) {
    console.warn('Home skin texture rejected:', error);
  }
}

export function initSkin(side) {
  window.addEventListener('chill-skin', event => showSkin(side, event.detail));
  window.addEventListener('skin-motion-changed', () => { if (motion) motion.configure(readMotion()); });
}
