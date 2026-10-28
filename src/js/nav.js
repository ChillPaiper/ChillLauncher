// Pages (settings, mods, skin, rooms, console) share the area next to the rail,
// so only one is open at a time. Each module still opens and closes its own
// page; this module only reacts to that and keeps the rail in sync.

import { placeIndicator } from './motion.js';

const isOpen = page => !page.classList.contains('hidden');

function closePage(page) {
  const close = page.querySelector('.modal-close');
  if (close instanceof HTMLElement) close.click();
  else page.classList.add('hidden');
}

export function initNavigation() {
  const pages = [...document.querySelectorAll('.modal-overlay.page')];
  const links = [...document.querySelectorAll('#rail .rail-link')];
  const home = document.getElementById('nav-home');
  const rail = document.getElementById('rail');
  const stage = document.getElementById('main-banner');
  const indicator = document.createElement('span');
  indicator.className = 'rail-indicator';
  indicator.setAttribute('aria-hidden', 'true');
  rail?.prepend(indicator);
  const currentLink = () => links.find(link => link.classList.contains('is-current'));
  let previous;

  // Replays the home entrance when the last page closes.
  const replayStage = () => {
    if (!stage) return;
    stage.classList.remove('is-entering');
    void stage.offsetWidth;
    stage.classList.add('is-entering');
  };

  const syncRail = () => {
    const current = pages.find(isOpen)?.id;
    for (const link of links) {
      const active = current ? link.dataset.page === current : link === home;
      link.classList.toggle('is-current', active);
      if (active) link.setAttribute('aria-current', 'page');
      else link.removeAttribute('aria-current');
    }
    placeIndicator(indicator, currentLink(), false, links);
    if (previous && !current) replayStage();
    previous = current;
  };
  // Layout shifts inside the rail (account loaded, window resized) move the highlight without animating.
  const railSizes = new ResizeObserver(() => placeIndicator(indicator, currentLink(), true, links));
  for (const element of rail ? [rail, ...rail.children] : []) if (element !== indicator) railSizes.observe(element);

  const observer = new MutationObserver(records => {
    for (const { target } of records) {
      if (!isOpen(target)) continue;
      for (const other of pages) if (other !== target && isOpen(other)) closePage(other);
    }
    syncRail();
  });
  for (const page of pages) observer.observe(page, { attributes: true, attributeFilter: ['class'] });

  home?.addEventListener('click', () => {
    for (const page of pages) if (isOpen(page)) closePage(page);
  });

  // Pages cover the main panel down to the dock (progress and launch bar), which stays usable.
  const main = document.getElementById('main');
  const dock = [document.getElementById('progress-area'), document.getElementById('launch-area')].filter(Boolean);
  const root = document.documentElement;
  const measure = () => {
    if (!main) return;
    const box = main.getBoundingClientRect();
    const visible = dock.filter(element => element.offsetHeight > 0);
    const dockTop = visible.length ? Math.min(...visible.map(element => element.getBoundingClientRect().top)) : box.bottom;
    root.style.setProperty('--page-top', `${box.top}px`);
    root.style.setProperty('--page-left', `${box.left}px`);
    root.style.setProperty('--page-right', `${innerWidth - box.right}px`);
    root.style.setProperty('--page-bottom', `${innerHeight - dockTop}px`);
  };
  const resize = new ResizeObserver(measure);
  for (const element of [main, ...dock].filter(Boolean)) resize.observe(element);
  addEventListener('resize', measure);
  measure();
  syncRail();
}
