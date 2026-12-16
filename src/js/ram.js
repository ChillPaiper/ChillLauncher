import { setText } from './i18n.js';

export const RAM_MIN = 512;
const STEP = 256;

let range, field, track, presets = [];
let max = 7680, recommended = 2048, total = 8192, value = 2048, shown = 2048, velocity = 0, frame = 0, typing = 0;

const clamp = mb => Math.min(max, Math.max(RAM_MIN, Math.round(mb)));
// Dragging is continuous; the value snaps to 256 MB, and the right end is exactly the maximum.
const snap = mb => (mb >= max - STEP / 2 ? max : clamp(Math.round(mb / STEP) * STEP));
const paint = mb => track.style.setProperty('--ram-p', String(Math.min(1, Math.max(0, (mb - RAM_MIN) / Math.max(1, max - RAM_MIN)))));

let committed = 2048;
export const savedRam = () => committed;

function markPreset() {
  document.getElementById('ram-warning').hidden = value <= total * .75;
  for (const preset of presets) preset.classList.toggle('is-current', Number(preset.dataset.val) === value);
}

// A damped spring carries the knob. With `count` the number rolls along with it,
// but never past the target, so the field shows no overshoot.
function glide(target, count) {
  cancelAnimationFrame(frame);
  const low = Math.min(shown, target), high = Math.max(shown, target);
  const show = mb => {
    if (count && document.activeElement !== field) field.value = String(Math.round(Math.min(high, Math.max(low, mb))));
  };
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) {
    shown = target; velocity = 0; paint(target); show(target);
    return;
  }
  let last = performance.now();
  const step = now => {
    const dt = Math.min(0.032, Math.max(0, now - last) / 1000);
    last = now;
    velocity += (-260 * (shown - target) - 24 * velocity) * dt;
    shown += velocity * dt;
    if (Math.abs(shown - target) < 0.5 && Math.abs(velocity) < 4) { shown = target; velocity = 0; }
    paint(shown);
    show(shown);
    if (shown !== target) frame = requestAnimationFrame(step);
  };
  frame = requestAnimationFrame(step);
}

// A change made by the user: the knob glides and the settings form hears about it.
function commit(mb, count = true) {
  value = clamp(mb);
  range.value = String(value);
  markPreset();
  glide(value, count);
  track.dispatchEvent(new CustomEvent('ram-change', { bubbles: true }));
}

export function setRam(mb, animate = false) {
  clearTimeout(typing);
  value = clamp(Number(mb) || recommended);
  range.value = String(value);
  markPreset();
  if (animate) {
    glide(value, true);
    return;
  }
  cancelAnimationFrame(frame);
  shown = value; velocity = 0;
  field.value = String(value);
  paint(value);
}

export const getRam = () => value;

export function initRam(limits) {
  if (limits) {
    ({ max, total, recommended } = limits);
    committed = limits.selected;
    localStorage.setItem('ram_mb', String(committed));
  }
  window.addEventListener('settings-saved', () => { committed = value; });
  range = document.getElementById('ram-slider');
  field = document.getElementById('ram-input');
  track = document.getElementById('ram-track');
  range.max = String(max);
  range.disabled = max === RAM_MIN;
  setText(document.getElementById('ram-info'), 'Рекомендуется ' + recommended + ' МБ, максимум ' + max + ' МБ.');
  presets = (limits?.presets || []).map(mb => {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'ram-preset';
    button.dataset.val = String(mb);
    setText(button, mb / 1024 + ' ГБ');
    return button;
  });
  document.querySelector('.ram-presets').replaceChildren(...presets);
  // While dragging, the knob stays exactly under the pointer; on release it springs onto the snapped value.
  range.addEventListener('input', () => {
    const raw = Number(range.value);
    value = snap(raw);
    field.value = String(value);
    markPreset();
    cancelAnimationFrame(frame);
    shown = raw; velocity = 0;
    paint(raw);
    track.dispatchEvent(new CustomEvent('ram-change', { bubbles: true }));
  });
  range.addEventListener('change', () => {
    range.value = String(value);
    glide(value, false);
  });
  // The native range moves by 1 MB per key; keys move by whole steps instead.
  range.addEventListener('keydown', event => {
    const target = {
      ArrowLeft: value - STEP, ArrowDown: value - STEP, ArrowRight: value + STEP, ArrowUp: value + STEP,
      PageDown: value - 4 * STEP, PageUp: value + 4 * STEP, Home: RAM_MIN, End: max,
    }[event.key];
    if (target === undefined) return;
    event.preventDefault();
    commit(target);
  });
  // Typing moves the knob after a short pause; leaving the field also tidies the number.
  field.addEventListener('input', () => {
    const digits = field.value.replace(/\D/g, '').slice(0, 6);
    if (digits !== field.value) field.value = digits;
    clearTimeout(typing);
    typing = setTimeout(() => { if (Number(digits) >= RAM_MIN) commit(Number(digits), false); }, 450);
  });
  field.addEventListener('change', () => {
    clearTimeout(typing);
    commit(Number(field.value) || value, false);
    field.value = String(value);
  });
  field.addEventListener('keydown', event => {
    if (event.key === 'Enter') field.blur();
    if (event.key === 'Escape') { field.value = String(value); field.blur(); }
  });
  for (const preset of presets) preset.addEventListener('click', () => commit(Number(preset.dataset.val)));
  setRam(committed);
  return Boolean(limits?.adjusted);
}
