// Motion helpers: one highlight glides between the items of a group (the rail,
// tabs, segmented controls) instead of each item painting its own background.

const GLIDE_MS = 680;
const FRAMES = 40;

// A damped spring from 0 to 1 after `t` seconds.
function spring(t, omega, zeta) {
  const decay = Math.exp(-zeta * omega * t);
  const wd = omega * Math.sqrt(1 - zeta * zeta);
  return 1 - decay * (Math.cos(wd * t) + (zeta * omega / wd) * Math.sin(wd * t));
}

// One axis of the glide. The leading edge springs ahead and the trailing edge
// follows, so the highlight stretches on the way and settles into the target.
// Both edges stay between `lo` and `hi`: the highlight never leaves its group.
function edges(t, from, size0, to, size1, lo, hi) {
  const forward = to + size1 / 2 >= from + size0 / 2;
  const lead = spring(t, 17, 0.68), trail = spring(t, 11.5, 0.84);
  let near = from + (to - from) * (forward ? trail : lead);
  let far = from + size0 + (to + size1 - from - size0) * (forward ? lead : trail);
  // A long trip (the rail) stretches by half an item at most.
  const stretch = Math.max(size0, size1) * 0.5;
  const base = size0 + (size1 - size0) * trail;
  if (far - near > base + stretch) {
    if (forward) near = far - base - stretch;
    else far = near + base + stretch;
  }
  near = Math.max(lo, near);
  far = Math.min(hi, far);
  if (far - near < 4) far = near + 4;
  return [near, far - near];
}

const boxOf = el => ({ x: el.offsetLeft, y: el.offsetTop, w: el.offsetWidth, h: el.offsetHeight });

// Where the highlight is painted now, mid-glide included.
function shownBox(indicator) {
  const style = getComputedStyle(indicator);
  const [x = 0, y = 0] = style.translate === 'none' ? [] : style.translate.split(' ').map(parseFloat);
  const [sx = 1, sy = sx] = style.scale === 'none' ? [] : style.scale.split(' ').map(parseFloat);
  return { x, y, w: (parseFloat(style.width) || 0) * sx, h: (parseFloat(style.height) || 0) * sy };
}

function setBox(indicator, box) {
  indicator.style.translate = `${box.x}px ${box.y}px`;
  indicator.style.width = `${box.w}px`;
  indicator.style.height = `${box.h}px`;
}

// Moves `indicator` over `target`; both share the same offset parent. `items` are
// all the targets of the group: the highlight stays within their span. The first
// placement, and the first one after the group was hidden, jumps without animating.
export function placeIndicator(indicator, target, instant = false, items = [target]) {
  if (!target?.offsetParent) {
    indicator.style.opacity = '0';
    delete indicator.dataset.placed;
    indicator.glide?.cancel();
    indicator.target = null;
    return;
  }
  const to = boxOf(target);
  const last = indicator.target;
  if (last && last.x === to.x && last.y === to.y && last.w === to.w && last.h === to.h && indicator.dataset.placed) return;
  indicator.target = to;
  const from = shownBox(indicator);
  indicator.glide?.cancel();
  indicator.style.opacity = '1';
  setBox(indicator, to);
  if (instant || !indicator.dataset.placed || matchMedia('(prefers-reduced-motion: reduce)').matches) {
    indicator.dataset.placed = '1';
    return;
  }
  const shown = items.filter(item => item?.offsetParent).map(boxOf);
  const lo = { x: Math.min(...shown.map(b => b.x)), y: Math.min(...shown.map(b => b.y)) };
  const hi = { x: Math.max(...shown.map(b => b.x + b.w)), y: Math.max(...shown.map(b => b.y + b.h)) };
  // The box keeps the target's size; the glide only moves and scales it from its
  // top left corner, which the compositor animates even while a page is opening.
  const frames = [];
  for (let i = 0; i <= FRAMES; i++) {
    const t = (i / FRAMES) * GLIDE_MS / 1000;
    const [x, w] = i === FRAMES ? [to.x, to.w] : edges(t, from.x, from.w, to.x, to.w, lo.x, hi.x);
    const [y, h] = i === FRAMES ? [to.y, to.h] : edges(t, from.y, from.h, to.y, to.h, lo.y, hi.y);
    frames.push({ translate: `${x}px ${y}px`, scale: `${w / to.w} ${h / to.h}` });
  }
  indicator.glide = indicator.animate(frames, { duration: GLIDE_MS, easing: 'linear' });
}

// A pill behind the `.active` child of `group` that follows it when the class moves.
export function initSlidingPill(group) {
  const pill = document.createElement('span');
  pill.className = 'pill-indicator';
  pill.setAttribute('aria-hidden', 'true');
  group.prepend(pill);
  group.classList.add('has-pill');
  const items = () => [...group.children].filter(item => item !== pill);
  const update = () => placeIndicator(pill, group.querySelector(':scope > .active'), false, items());
  new MutationObserver(update).observe(group, { subtree: true, attributes: true, attributeFilter: ['class'] });
  const sizes = new ResizeObserver(update);
  sizes.observe(group);
  for (const item of items()) sizes.observe(item);
  update();
}

// Blocks that just appeared (a tab's body, a swapped list) rise into place one after another, the
// way a page's content does when it opens. Only translate and opacity, so it stays smooth. A page's
// own entrance would replay on blocks that were hidden, late and on top of this, so it is finished.
export function riseIn(elements, { step = 50, distance = 14 } = {}) {
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  const easing = getComputedStyle(document.documentElement).getPropertyValue('--ease-out').trim() || 'ease-out';
  elements.filter(el => el?.offsetParent).forEach((el, i) => {
    for (const running of el.getAnimations()) if (running.animationName) running.finish();
    el.rise?.cancel();
    el.rise = el.animate([{ opacity: 0, translate: `0 ${distance}px` }, { opacity: 1, translate: '0 0' }],
      { duration: 520, delay: i * step, easing, fill: 'backwards' });
  });
}

export function initMotion() {
  for (const group of document.querySelectorAll('.tabs, .segmented, .auth-tabs')) initSlidingPill(group);
}
