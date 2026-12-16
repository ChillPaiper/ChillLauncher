import { setAttr, setText } from './i18n.js';

function populateSnow(layer, flakes) {
  for (const { left, size, opacity, duration, delay, drift } of flakes) {
    const flake = document.createElement('i');
    flake.style.left = left + '%';
    flake.style.width = size + 'px';
    flake.style.opacity = opacity;
    flake.style.animationDuration = duration + 's';
    flake.style.animationDelay = delay + 's';
    flake.style.setProperty('--drift', drift + 'px');
    layer.append(flake);
  }
}

export function initLookEffects(read, write, { gradients, snow: flakes }) {
  const byId = id => document.getElementById(id);
  const rgb = byId('look-rgb');
  const snow = byId('look-snow');
  const layer = byId('home-snow');
  const palette = byId('look-gradients');
  const preview = byId('look-example');
  const name = byId('active-name');
  const root = document.documentElement;
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const buttons = gradients.map(([id, label, colors]) => {
    const button = document.createElement('button');
    button.type = 'button';
    button.style.setProperty('--sample', colors);
    setAttr(button, 'aria-label', label);
    setAttr(button, 'title', label);
    button.addEventListener('click', () => {
      write('look_gradient', id);
      refresh();
    });
    palette.append(button);
    return button;
  });
  function syncName() {
    preview.textContent = name.dataset.player || 'ChillLauncher';
  }
  function syncMotion() {
    root.classList.toggle('effects-paused', document.hidden);
    if (snow.checked && !reduced.matches) {
      if (!layer.childElementCount) populateSnow(layer, flakes);
    } else {
      layer.replaceChildren();
    }
  }
  function refresh() {
    const saved = read('look_gradient');
    const [selected, label, colors] = gradients.find(item => item[0] === saved) || gradients[0];
    root.style.setProperty('--name-gradient', colors);
    rgb.checked = read('look_rgb') === 'true';
    snow.checked = read('look_snow') === 'true';
    root.classList.toggle('rgb-enabled', rgb.checked);
    byId('look-gradient-row').hidden = !rgb.checked;
    setText(byId('look-gradient-name'), label);
    buttons.forEach((button, i) => button.setAttribute('aria-pressed', String(gradients[i][0] === selected)));
    syncName();
    syncMotion();
  }
  for (const [field, key] of [[rgb, 'look_rgb'], [snow, 'look_snow']]) {
    field.addEventListener('change', () => { write(key, String(field.checked)); refresh(); });
  }
  document.addEventListener('visibilitychange', syncMotion);
  reduced.addEventListener('change', syncMotion);
  window.addEventListener('account-changed', syncName);
  refresh();
  return refresh;
}
