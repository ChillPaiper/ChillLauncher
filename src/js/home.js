// Home, right column: the picture (the account's skin in 3D, see home-skin.js, which is the file
// to replace for a different picture) and the player's own numbers from the local play history.

import { setText, setHTML, t, getLanguage } from './i18n.js';
import { getActiveAccount } from './accounts.js';
import { initSkin } from './home-skin.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const side = document.getElementById('home-side');
const stage = document.getElementById('main-banner');
const reduce = matchMedia('(prefers-reduced-motion: reduce)');
const LOADER_NAMES = { vanilla: 'Vanilla', fabric: 'Fabric', forge: 'Forge', neoforge: 'NeoForge', optifine: 'OptiFine', forgeoptifine: 'ForgeOptiFine' };
const MONTHS = ['января', 'февраля', 'марта', 'апреля', 'мая', 'июня', 'июля', 'августа', 'сентября', 'октября', 'ноября', 'декабря'];
const WEEKS = 12;

// ── Numbers from the play history ────────────────────────────
function plural(n, one, few, many) {
  const m10 = n % 10, m100 = n % 100;
  return m10 === 1 && m100 !== 11 ? one : m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14) ? few : many;
}

const dayStart = date => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
function weekStart(date) {
  const day = new Date(dayStart(date));
  day.setDate(day.getDate() - ((day.getDay() + 6) % 7));
  return day.getTime();
}

function dateText(seconds, withYear) {
  const date = new Date(seconds * 1000);
  const lang = getLanguage();
  if (lang === 'en') {
    return date.toLocaleDateString('en-GB', { day: 'numeric', month: 'long', ...(withYear ? { year: 'numeric' } : {}) });
  }
  if (lang === 'sr') {
    return date.toLocaleDateString('sr-Latn-RS', { day: 'numeric', month: 'long', ...(withYear ? { year: 'numeric' } : {}) });
  }
  if (lang === 'sr-cyrl') {
    return date.toLocaleDateString('sr-Cyrl-RS', { day: 'numeric', month: 'long', ...(withYear ? { year: 'numeric' } : {}) });
  }
  return `${date.getDate()} ${MONTHS[date.getMonth()]}${withYear ? ` ${date.getFullYear()}` : ''}`;
}

function whenText(seconds) {
  const days = Math.round((dayStart(new Date()) - dayStart(new Date(seconds * 1000))) / 864e5);
  if (days <= 0) return t('сегодня');
  if (days === 1) return t('вчера');
  if (days < 7) return t(`${days} ${plural(days, 'день', 'дня', 'дней')} назад`);
  return dateText(seconds, false);
}

function durationText(seconds) {
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} ${plural(minutes, 'минута', 'минуты', 'минут')}`;
  const hours = Math.round(minutes / 60);
  return `${hours} ${plural(hours, 'час', 'часа', 'часов')}`;
}

function sizeText(bytes) {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1).replace('.', ',')} ГБ`;
  return `${Math.round(bytes / 1024 ** 2)} МБ`;
}

export function summarize(sessions, now = Date.now()) {
  const played = sessions.filter(s => s.end && s.end > s.start);
  const total = played.reduce((sum, s) => sum + (s.end - s.start), 0);
  const thisWeek = weekStart(new Date(now));
  const weeks = Array(WEEKS).fill(0);
  for (const s of played) {
    const back = Math.round((thisWeek - weekStart(new Date(s.start * 1000))) / (7 * 864e5));
    if (back >= 0 && back < WEEKS) weeks[WEEKS - 1 - back] += s.end - s.start;
  }
  const first = sessions.reduce((min, s) => Math.min(min, s.start), Infinity);
  const last = [...sessions].sort((a, b) => b.start - a.start)[0] || null;
  return { total, weeks, first: Number.isFinite(first) ? first : null, last };
}

export async function loadStats() {
  const gameDir = localStorage.getItem('game_dir') || '';
  const [history, installed, sizes, builds] = await Promise.all([
    invoke('get_play_history').catch(() => []),
    gameDir ? invoke('get_installed_versions', { gameDir }).catch(() => ({})) : {},
    gameDir ? invoke('get_installed_version_sizes', { gameDir }).catch(() => ({})) : {},
    invoke('list_builds').catch(() => []),
  ]);
  const versions = Object.values(installed || {}).filter(v => v?.installed).length;
  const disk = Object.values(sizes || {}).reduce((sum, value) => sum + (Number(value) || 0), 0);
  const stats = { ...summarize(Array.isArray(history) ? history : []), versions, builds: builds.length, disk };
  const build = stats.last?.build && builds.find(b => b.id === stats.last.build);
  if (build) stats.lastBuildName = `«${build.name}»`;
  return stats;
}

function renderStats(stats) {
  const hours = Math.floor(stats.total / 3600);
  const inMinutes = stats.total > 0 && hours === 0;
  const big = inMinutes ? Math.round(stats.total / 60) : hours;
  const big$ = side.querySelector('.stats-big');
  big$.dataset.count = big;
  setText(big$, big, false);
  setText(side.querySelector('.stats-big-unit'), inMinutes ? plural(big, 'минута', 'минуты', 'минут') : plural(big, 'час', 'часа', 'часов'));

  const max = Math.max(...stats.weeks, 1);
  side.querySelectorAll('.stats-bars span').forEach((bar, i) => {
    bar.style.setProperty('--h', Math.max(stats.weeks[i] / max, stats.weeks[i] > 0 ? 0.04 : 0).toFixed(3));
  });
  const week = Math.round(stats.weeks[WEEKS - 1] / 3600);
  const weekText = stats.weeks[WEEKS - 1] && week === 0 ? durationText(stats.weeks[WEEKS - 1]) : `${week} ${plural(week, 'час', 'часа', 'часов')}`;
  setText(side.querySelector('.stats-week'), weekText);

  setText(side.querySelector('.stats-versions dt'), plural(stats.versions, 'Версия', 'Версии', 'Версий'));
  side.querySelector('.stats-versions dd').dataset.count = stats.versions;
  setText(side.querySelector('.stats-versions dd'), stats.versions, false);
  setText(side.querySelector('.stats-builds dt'), plural(stats.builds, 'Сборка', 'Сборки', 'Сборок'));
  side.querySelector('.stats-builds dd').dataset.count = stats.builds;
  setText(side.querySelector('.stats-builds dd'), stats.builds, false);
  setText(side.querySelector('.stats-disk dd'), stats.disk ? sizeText(stats.disk) : '0 МБ');

  const last = side.querySelector('.stats-last');
  if (stats.last) {
    const target = stats.lastBuildName || `${stats.last.version} ${LOADER_NAMES[stats.last.loader] || ''}`.trim();
    const length = stats.last.end ? `, ${t(durationText(stats.last.end - stats.last.start))}` : '';
    setText(last, t('Последняя игра {0}{1} на {2}').replace('{0}', whenText(stats.last.start)).replace('{1}', length).replace('{2}', target), false);
  } else {
    setText(last, 'Здесь появится твоя статистика, когда сыграешь первую игру.');
  }
  side.classList.toggle('is-empty', !stats.last);
  if (stats.first) side.dataset.since = stats.first;
  else delete side.dataset.since;
  renderAccount();
}

function renderAccount() {
  const account = getActiveAccount();
  const name = side.querySelector('.player-name');
  name.toggleAttribute('data-player', Boolean(account));
  setText(name, account?.username || 'Без аккаунта', !account);
  const source = { elyby: 'Ely.by', microsoft: 'Microsoft', offline: 'Без входа' }[account?.type] || '';
  const since = Number(side.dataset.since);
  const sub = side.querySelector('.player-sub');
  if (since) {
    setText(sub, t('{0}, играет с {1}').replace('{0}', t(source)).replace('{1}', dateText(since, true)).replace(/^, /, ''), false);
  } else {
    setText(sub, source);
  }
}

async function refreshStats() {
  try {
    renderStats(await loadStats());
  } catch (error) {
    console.warn('Home statistics are unavailable:', error);
  }
}

// Counts the figures up once per home entrance (a few frames, then idle).
function countUp() {
  if (reduce.matches) return;
  for (const el of side.querySelectorAll('[data-count]')) {
    const target = Number(el.dataset.count) || 0;
    const start = performance.now() + 300;
    const tick = now => {
      const progress = Math.min(1, Math.max(0, (now - start) / 900));
      el.textContent = String(Math.round(target * (1 - Math.pow(1 - progress, 4))));
      if (progress < 1) requestAnimationFrame(tick);
    };
    el.textContent = '0';
    requestAnimationFrame(tick);
  }
}

function markup() {
  setHTML(side, `
    <div class="player-view" title="Потяни, чтобы повернуть"></div>
    <div class="player-head">
      <div class="player-name" data-i18n-ignore></div>
      <div class="player-sub"></div>
    </div>
    <div class="stats">
      <div class="stats-hero">
        <span class="stats-big" data-count="0">0</span>
        <span class="stats-big-label"><b class="stats-big-unit">часов</b><span>в игре через ChillLauncher</span></span>
      </div>
      <figure class="stats-weeks">
        <div class="stats-bars">${Array.from({ length: WEEKS }, (_, i) => `<span style="--n:${i}"${i === WEEKS - 1 ? ' class="is-now"' : ''}></span>`).join('')}</div>
        <figcaption class="stats-axis"><span>12 недель назад</span><span>эта неделя <b class="stats-week">0 часов</b></span></figcaption>
      </figure>
      <dl class="stats-grid">
        <div class="stats-versions"><dt>Версии</dt><dd>0</dd></div>
        <div class="stats-builds"><dt>Сборки</dt><dd>0</dd></div>
        <div class="stats-disk"><dt>На диске</dt><dd>0 МБ</dd></div>
      </dl>
      <p class="stats-last"></p>
    </div>`);
}

export function initHome() {
  if (!side) return;
  markup();
  initSkin(side);
  window.addEventListener('account-changed', renderAccount);
  window.addEventListener('language-changed', () => refreshStats());
  listen('game-exit', () => refreshStats()).catch(() => {});
  listen('game-started', () => setTimeout(refreshStats, 500)).catch(() => {});
  // Replays the count with the home entrance (nav.js re-adds .is-entering when the last page closes).
  new MutationObserver(() => {
    if (!stage.classList.contains('is-entering')) return;
    refreshStats().then(countUp);
  }).observe(stage, { attributes: true, attributeFilter: ['class'] });
  renderAccount();
  refreshStats().then(countUp);
}
