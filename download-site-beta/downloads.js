const picker = document.querySelector('.download-picker');
const version = picker.dataset.version;
const base = `https://github.com/ChillPaiper/ChillLauncher/releases/download/v${version}/`;
const primary = document.getElementById('download-primary');
const secondary = document.getElementById('download-secondary');
const familyValue = () => document.querySelector('input[name="linux-family"]:checked')?.value || 'debian';
const text = (id, value) => { document.getElementById(id).textContent = value; };
const image = `ChillLauncher-${version}-linux-x86_64.AppImage`;
const choices = {
  debian: {
    file: `ChillLauncher-${version}-linux-amd64.deb`,
    detail: `Пакет .deb · ${version} · x64`,
    intro: 'Открой скачанный .deb в менеджере приложений и нажми «Установить». Или открой терминал в папке со скачанным файлом и выполни:',
    command: `sudo apt install ./ChillLauncher-${version}-linux-amd64.deb`,
    finish: 'После установки открой ChillLauncher из меню приложений. Java установится при необходимости.',
    compatibility: 'Нужны WebKitGTK 4.1 и OpenSSL 3. Для Astra доступность пакета зависит от версии системы.',
  },
  arch: {
    file: `ChillLauncher-${version}-linux-x86_64.pkg.tar.zst`,
    detail: `Пакет pacman · ${version} · x64`,
    intro: 'Открой терминал в папке со скачанным файлом и установи готовый пакет. Собирать лаунчер из исходников не нужно:',
    command: `sudo pacman -U ./ChillLauncher-${version}-linux-x86_64.pkg.tar.zst`,
    finish: 'После установки открой ChillLauncher из меню приложений. Java установится при необходимости.',
    compatibility: 'Зависимости установит pacman из репозиториев твоей системы.',
  },
  appimage: {
    file: image,
    detail: `AppImage · ${version} · x64`,
    intro: 'AppImage запускается без установки. Открой терминал в папке со скачанным файлом и выполни:',
    command: `chmod +x ${image}\n./${image}`,
    finish: 'После первого запуска выбери папку Minecraft. Java установится при необходимости.',
    compatibility: `Если недоступен FUSE, запусти ./${image} --appimage-extract-and-run. AppImage рассчитан на современные системы Linux x64.`,
  },
};
let copyTimer;
const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
const easing = name => getComputedStyle(document.documentElement).getPropertyValue(name).trim() || 'ease-out';
// Restart the short fade on the download buttons so a changed label never just snaps.
function pulse() {
  for (const button of [primary, secondary]) {
    button.classList.remove('is-swapping');
    void button.offsetWidth;
    button.classList.add('is-swapping');
  }
}
// The Linux rows fold open and shut: the height springs and the content fades, so
// the buttons between them glide instead of jumping. `from` is the height before the change.
const folds = [document.getElementById('linux-family-row'), document.getElementById('linux-install-guide')];
function fold(inner, open, from) {
  const shell = inner.parentElement;
  const faded = inner.fade ? Number(getComputedStyle(inner).opacity) : 1;
  shell.glide?.cancel();
  inner.fade?.cancel();
  inner.fade = null;
  inner.hidden = false;
  const to = open ? shell.offsetHeight : 0;
  if (from == null || calm || Math.abs(to - from) < 1) {
    inner.hidden = !open;
    return;
  }
  shell.classList.add('is-folding');
  if (!open) inner.fade = inner.animate([{ opacity: faded }, { opacity: 0, translate: '0 -10px' }], { duration: 320, easing: 'ease-in-out', fill: 'forwards' });
  else if (faded < 1) inner.fade = inner.animate([{ opacity: faded }, { opacity: 1 }], { duration: 260 });
  shell.glide = shell.animate([{ height: `${from}px` }, { height: `${to}px` }], { duration: open ? 680 : 580, easing: open ? easing('--spring-soft') : 'cubic-bezier(.45, 0, .2, 1)' });
  shell.glide.onfinish = () => {
    shell.classList.remove('is-folding');
    shell.glide = null;
    if (open) return;
    inner.hidden = true;
    inner.fade?.cancel();
    inner.fade = null;
  };
}
function render(animate = false) {
  const linux = document.querySelector('input[name="download-os"]:checked').value === 'linux';
  const heights = folds.map(inner => inner.parentElement.getBoundingClientRect().height);
  fill(linux);
  folds.forEach((inner, index) => fold(inner, linux, animate ? heights[index] : null));
}
function fill(linux) {
  const family = familyValue();
  clearTimeout(copyTimer);
  text('copy-install-command', 'Копировать');
  if (!linux) {
    primary.href = `${base}ChillLauncher-Setup-${version}.exe`;
    secondary.href = `${base}ChillLauncher.exe`;
    secondary.hidden = false;
    text('download-label', 'Скачать для Windows');
    text('download-detail', `Установщик · ${version} · RU / EN`);
    text('download-secondary-label', 'Portable');
    text('download-footnote', 'Windows 10 / 11 · x64 · Java установится при необходимости');
    return;
  }
  const choice = choices[family] || choices.debian;
  primary.href = base + choice.file;
  secondary.href = base + image;
  secondary.hidden = family === 'appimage';
  text('download-label', 'Скачать для Linux');
  text('download-detail', choice.detail);
  text('download-secondary-label', 'AppImage');
  text('download-footnote', 'Linux · x64 · RU / EN');
  text('install-intro', choice.intro);
  text('install-command', choice.command);
  text('install-finish', choice.finish);
  text('install-compatibility', choice.compatibility);
}
// One pill glides under the checked system, as the launcher's tabs do: the leading
// edge springs ahead, the trailing edge follows, and the pill never leaves the group.
// Only translate and scale animate, so the compositor keeps it smooth.
const osOptions = document.querySelector('.os-options');
const osPill = document.createElement('span');
osPill.className = 'os-pill';
osPill.setAttribute('aria-hidden', 'true');
osOptions.prepend(osPill);
osOptions.classList.add('has-pill');
const GLIDE_MS = 680;
function spring(t, omega, zeta) {
  const decay = Math.exp(-zeta * omega * t);
  const wd = omega * Math.sqrt(1 - zeta * zeta);
  return 1 - decay * (Math.cos(wd * t) + (zeta * omega / wd) * Math.sin(wd * t));
}
function edges(t, from, size0, to, size1, lo, hi) {
  const forward = to + size1 / 2 >= from + size0 / 2;
  const lead = spring(t, 17, 0.68), trail = spring(t, 11.5, 0.84);
  let near = from + (to - from) * (forward ? trail : lead);
  let far = from + size0 + (to + size1 - from - size0) * (forward ? lead : trail);
  const stretch = Math.max(size0, size1) * 0.5;
  const base = size0 + (size1 - size0) * trail;
  if (far - near > base + stretch) {
    if (forward) near = far - base - stretch;
    else far = near + base + stretch;
  }
  near = Math.max(lo, near);
  far = Math.min(hi, far);
  return [near, Math.max(4, far - near)];
}
function placeOsPill(instant) {
  const labels = [...osOptions.querySelectorAll('label')];
  const label = osOptions.querySelector('input:checked').closest('label');
  const to = { x: label.offsetLeft, y: label.offsetTop, w: label.offsetWidth, h: label.offsetHeight };
  const last = osPill.target;
  if (last && last.x === to.x && last.y === to.y && last.w === to.w && last.h === to.h) return;
  osPill.target = to;
  const style = getComputedStyle(osPill);
  const [x0 = 0] = style.translate === 'none' ? [] : style.translate.split(' ').map(parseFloat);
  const [sx = 1] = style.scale === 'none' ? [] : style.scale.split(' ').map(parseFloat);
  const from = { x: x0, w: (parseFloat(style.width) || 0) * sx };
  osPill.glide?.cancel();
  osPill.style.translate = `${to.x}px ${to.y}px`;
  osPill.style.width = `${to.w}px`;
  osPill.style.height = `${to.h}px`;
  if (instant || !last || calm) return;
  const lo = Math.min(...labels.map(item => item.offsetLeft));
  const hi = Math.max(...labels.map(item => item.offsetLeft + item.offsetWidth));
  const frames = [];
  for (let i = 0; i <= 40; i++) {
    const [x, w] = i === 40 ? [to.x, to.w] : edges((i / 40) * GLIDE_MS / 1000, from.x, from.w, to.x, to.w, lo, hi);
    frames.push({ translate: `${x}px ${to.y}px`, scale: `${w / to.w} 1` });
  }
  osPill.glide = osPill.animate(frames, { duration: GLIDE_MS, easing: 'linear' });
}
new ResizeObserver(() => placeOsPill(true)).observe(osOptions);
for (const radio of document.querySelectorAll('input[name="download-os"], input[name="linux-family"]')) {
  radio.addEventListener('change', () => { render(true); pulse(); placeOsPill(false); });
}
document.getElementById('copy-install-command').addEventListener('click', async event => {
  const button = event.currentTarget;
  try {
    await navigator.clipboard.writeText(document.getElementById('install-command').textContent);
    text('copy-install-command', 'Скопировано');
    button.classList.remove('is-copied');
    void button.offsetWidth;
    button.classList.add('is-copied');
    copyTimer = setTimeout(() => { text('copy-install-command', 'Копировать'); button.classList.remove('is-copied'); }, 2000);
  } catch {
    text('copy-install-command', 'Выдели команду');
  }
});
const platform = navigator.userAgentData?.platform || navigator.platform || navigator.userAgent;
if (/linux/i.test(platform) && !/android/i.test(navigator.userAgent)) document.querySelector('input[name="download-os"][value="linux"]').checked = true;
render();

// Features and the footer rise in as they scroll into view; rows that appear together go one by one.
const revealed = [document.querySelector('.features h2'), ...document.querySelectorAll('.feature-list > div'), document.querySelector('.site-footer')].filter(Boolean);
if (!calm && 'IntersectionObserver' in window) {
  for (const element of revealed) element.classList.add('reveal');
  document.documentElement.classList.add('can-reveal');
  const observer = new IntersectionObserver(entries => {
    const visible = entries.filter(entry => entry.isIntersecting);
    visible.forEach((entry, index) => {
      entry.target.style.setProperty('--d', `${index * 80}ms`);
      entry.target.classList.add('is-revealed');
      observer.unobserve(entry.target);
    });
  }, { rootMargin: '0px 0px -8% 0px', threshold: 0.15 });
  for (const element of revealed) observer.observe(element);
}

// The screenshot tilts toward a mouse pointer; touch screens keep it flat.
const shot = document.querySelector('.hero-shot');
if (shot && !calm && matchMedia('(hover: hover) and (pointer: fine)').matches) {
  shot.addEventListener('pointermove', event => {
    const box = shot.getBoundingClientRect();
    const x = (event.clientX - box.left) / box.width - 0.5;
    const y = (event.clientY - box.top) / box.height - 0.5;
    shot.style.setProperty('--tilt-x', `${(-y * 5).toFixed(2)}deg`);
    shot.style.setProperty('--tilt-y', `${(x * 6).toFixed(2)}deg`);
    shot.style.setProperty('--glare-x', `${((x + 0.5) * 100).toFixed(1)}%`);
    shot.style.setProperty('--glare-y', `${((y + 0.5) * 100).toFixed(1)}%`);
    shot.classList.add('is-tilting');
  });
  shot.addEventListener('pointerleave', () => {
    for (const name of ['--tilt-x', '--tilt-y', '--glare-x', '--glare-y']) shot.style.removeProperty(name);
    shot.classList.remove('is-tilting');
  });
}
