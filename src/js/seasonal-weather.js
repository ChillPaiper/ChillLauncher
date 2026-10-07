import { onThemeChange } from './themes.js';
import { edgeOpacity, landingOpacity } from './seasonal-weather-math.js';

// Weather uses seconds and CSS pixels, independent of frame rate and DPI.
export function initSeasonalWeather() {
  const wrap = document.getElementById('hero-art-wrap');
  const scene = document.getElementById('main-banner');
  const art = document.getElementById('hero-art');
  if (!scene || !wrap || !art || scene.querySelector('.seasonal-weather')) return;
  const canvas = document.createElement('canvas');
  canvas.className = 'seasonal-weather';
  canvas.setAttribute('aria-hidden', 'true');
  scene.appendChild(canvas);
  const ctx = canvas.getContext('2d');
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  let width = 0, height = 0, theme = 'classic', flakes = [], frame = 0, last = 0, time = 0;
  let snowSurface = [], imageBox = null;
  const random = (a, b) => a + Math.random() * (b - a);
  const snowy = () => ['winter', 'new-year'].includes(theme);

  function resize() {
    const oldWidth = width, oldHeight = height;
    width = canvas.clientWidth; height = canvas.clientHeight;
    if (oldWidth && oldHeight) {
      for (const p of flakes) { p.x *= width / oldWidth; p.y *= height / oldHeight; }
    }
    const scale = Math.min(devicePixelRatio || 1, 2);
    canvas.width = Math.round(width * scale); canvas.height = Math.round(height * scale);
    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    mapSnow();
  }

  function mapSnow() {
    snowSurface = []; imageBox = null;
    if (!snowy() || !art.complete || !art.naturalWidth) return;
    // Sample the actual transparent artwork, so snow lands on the tree and
    // ground rather than on a fixed horizontal line in front of the island.
    const sample = document.createElement('canvas'); sample.width = sample.height = 384;
    const sampleCtx = sample.getContext('2d', { willReadFrequently: true });
    try {
      sampleCtx.drawImage(art, 0, 0, 384, 384);
      const pixels = sampleCtx.getImageData(0, 0, 384, 384).data;
      for (let x = 0; x < 384; x++) {
        for (let y = 0; y < 330; y++) {
          const i = (y * 384 + x) * 4;
          const [r, g, b, a] = pixels.subarray(i, i + 4);
          if (a > 180 && r > 194 && g > 204 && b > 204 && Math.max(r, g, b) - Math.min(r, g, b) < 42) {
            snowSurface[x] = y / 384; break;
          }
        }
      }
      updateImageBox();
    } catch { /* A missing image keeps snowfall in the surrounding air. */ }
  }

  function updateImageBox() {
    const bounds = canvas.getBoundingClientRect(), rect = art.getBoundingClientRect();
    if (!bounds.width || !bounds.height) return;
    const sx = width / bounds.width, sy = height / bounds.height;
    const ratio = art.naturalWidth / art.naturalHeight || 1;
    const contentWidth = Math.min(rect.width, rect.height * ratio);
    const contentHeight = contentWidth / ratio;
    // The weather covers the whole banner; only the artwork rises and floats.
    imageBox = {
      x: (rect.left - bounds.left + (rect.width - contentWidth) / 2) * sx,
      y: (rect.top - bounds.top + (rect.height - contentHeight) / 2) * sy,
      width: contentWidth * sx, height: contentHeight * sy,
    };
  }

  function particle(initial = false) {
    const snow = snowy();
    return {
      x: random(0, 1) * width, y: initial ? random(-.2, 1) * height : random(-.15, -.02) * height,
      speed: snow ? random(17, 42) : random(18, 34), size: snow ? random(1, 2.9) : random(3, 6.5),
      phase: random(0, Math.PI * 2), sway: snow ? random(5, 15) : random(14, 32),
      rotation: random(0, Math.PI * 2), spin: random(-.55, .55),
      depth: random(.4, .95), landed: 0, color: Math.floor(random(0, 4)),
    };
  }

  function reset() {
    cancelAnimationFrame(frame); frame = 0; last = 0; time = 0;
    ctx.clearRect(0, 0, width, height);
    const baseCount = snowy() ? 140 : theme === 'autumn' ? 66 : theme === 'spring' ? 56 : theme === 'end' ? 28 : 0;
    const count = Math.round(baseCount * Math.min(2, width / 480));
    flakes = Array.from({ length: count }, () => particle(true));
    mapSnow(); start();
  }

  function drawLeaf(p, x) {
    ctx.save(); ctx.translate(x, p.y); ctx.rotate(p.rotation);
    // A petal turns edge-on before opening again, without abrupt reversals.
    ctx.scale(.45 + .55 * Math.abs(Math.cos(time * .7 + p.phase)), 1);
    ctx.fillStyle = theme === 'spring'
      ? ['#ffe0ea', '#f9b8d0', '#fff1f4', '#ec9abc'][p.color]
      : ['#edb363', '#d58745', '#b95e39', '#f2cb81'][p.color];
    ctx.globalAlpha = p.depth * edgeOpacity(x, p.y, width, height);
    ctx.beginPath(); ctx.moveTo(0, -p.size);
    ctx.bezierCurveTo(p.size, -p.size, p.size, p.size * .5, 0, p.size);
    ctx.bezierCurveTo(-p.size, p.size * .5, -p.size, -p.size, 0, -p.size); ctx.fill();
    ctx.restore();
  }

  function drawSnow(p, x, dt) {
    let contact;
    if (imageBox && x >= imageBox.x && x < imageBox.x + imageBox.width) {
      const column = Math.floor((x - imageBox.x) / imageBox.width * 384);
      if (snowSurface[column] !== undefined) contact = imageBox.y + snowSurface[column] * imageBox.height;
    }
    if (!p.landed && contact !== undefined && p.y >= contact && p.y - p.speed * dt < contact + 2) {
      p.y = contact; p.x = x; p.landed = .001;
    }
    if (p.landed) p.landed += dt;
    const fade = p.landed ? landingOpacity(p.landed) : 1;
    ctx.globalAlpha = p.depth * fade * edgeOpacity(p.landed ? p.x : x, p.y, width, height);
    ctx.fillStyle = '#f3fbff';
    ctx.beginPath(); ctx.ellipse(p.landed ? p.x : x, p.y, p.size * (p.landed ? 1.6 : 1), p.size * (p.landed ? .45 : 1), 0, 0, Math.PI * 2); ctx.fill();
  }

  function drawVoid(p, x) {
    ctx.globalAlpha = p.depth * (.35 + .25 * Math.sin(time * .6 + p.phase)) * edgeOpacity(x, p.y, width, height);
    ctx.fillStyle = ['#bb81e3', '#9364b7', '#d2a3f0', '#7c6198'][p.color];
    const size = Math.max(1, p.size * .35);
    ctx.fillRect(x, p.y, size, size);
  }

  function drawBats() {
    const box = imageBox || { x: width * .52, y: height * .15, width: width * .45, height: height * .7 };
    // All three animated bats orbit the island; there is no static CSS bat.
    for (let i = 0; i < 3; i++) {
      const angle = time * (.17 + i * .016) + i * 2.1;
      const x = box.x + box.width * (.49 + Math.cos(angle) * (.35 - i * .04));
      const y = box.y + box.height * (.22 + Math.sin(angle) * .09 + Math.sin(angle * 2) * .035);
      ctx.save(); ctx.translate(x, y); ctx.rotate(Math.cos(angle) * .12);
      ctx.scale(1 - i * .17, 1 - i * .17); ctx.globalAlpha = .82 - i * .14;
      ctx.fillStyle = '#27152d';
      const lift = Math.sin(time * 12 + i * 1.7) * 6;
      for (const side of [-1, 1]) {
        ctx.save(); ctx.scale(side, 1); ctx.beginPath(); ctx.moveTo(0, 0);
        ctx.bezierCurveTo(7, -11 - lift, 14, -10 - lift, 23, -4 - lift);
        ctx.quadraticCurveTo(16, -2, 15, 5); ctx.quadraticCurveTo(9, 0, 7, 7);
        ctx.quadraticCurveTo(3, 2, 0, 4); ctx.fill(); ctx.restore();
      }
      ctx.beginPath(); ctx.ellipse(0, 1, 3.2, 6, 0, 0, Math.PI * 2); ctx.fill();
      ctx.beginPath(); ctx.moveTo(-3, -3); ctx.lineTo(-3, -9); ctx.lineTo(0, -5); ctx.lineTo(3, -9); ctx.lineTo(3, -3); ctx.fill();
      ctx.restore();
    }
  }

  function draw(now) {
    frame = 0;
    const dt = last ? Math.min((now - last) / 1000, .05) : 0; last = now; time += dt;
    ctx.clearRect(0, 0, width, height);
    if (snowy() || theme === 'halloween') {
      updateImageBox();
    }
    for (let i = 0; i < flakes.length; i++) {
      const p = flakes[i];
      if (!p.landed) { p.y += p.speed * dt * (theme === 'end' ? -.25 : 1); p.x += (snowy() ? 2 : theme === 'end' ? -1 : 5) * dt; p.rotation += p.spin * dt; }
      const x = p.x + (p.landed ? 0 : Math.sin(time * .7 + p.phase) * p.sway);
      if (snowy()) drawSnow(p, x, dt); else if (theme === 'end') drawVoid(p, x); else drawLeaf(p, x);
      if (p.y > height + 15 || p.y < -height * .25 || p.x > width + 30 || p.x < -30 || p.landed > 1.3) {
        flakes[i] = particle();
        if (theme === 'end') flakes[i].y = height + 5;
      }
    }
    ctx.globalAlpha = 1;
    if (theme === 'halloween') drawBats();
    start();
  }

  function start() {
    if (!frame && !document.hidden && !reduced.matches && width > 0 && (flakes.length || theme === 'halloween')) frame = requestAnimationFrame(draw);
  }
  new ResizeObserver(resize).observe(scene);
  art.addEventListener('load', mapSnow);
  wrap.addEventListener('animationend', mapSnow);
  document.addEventListener('visibilitychange', () => { cancelAnimationFrame(frame); frame = 0; last = 0; start(); });
  reduced.addEventListener('change', reset);
  resize();
  onThemeChange(value => { theme = value.id; reset(); });
}
