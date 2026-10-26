const picker = document.querySelector('.download-picker');
const version = picker.dataset.version;
const base = `release-${version}/`;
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
// Restart the short fade on the download buttons so a changed label never just snaps.
function pulse() {
  for (const button of [primary, secondary]) {
    button.classList.remove('is-swapping');
    void button.offsetWidth;
    button.classList.add('is-swapping');
  }
}
function render() {
  const linux = document.querySelector('input[name="download-os"]:checked').value === 'linux';
  const family = familyValue();
  document.getElementById('linux-family-row').hidden = !linux;
  document.getElementById('linux-install-guide').hidden = !linux;
  clearTimeout(copyTimer);
  text('copy-install-command', 'Копировать');
  if (!linux) {
    primary.href = `${base}ChillLauncher-Setup-${version}.exe?build=20261026-release185`;
    secondary.href = `${base}ChillLauncher.exe?build=20261026-release185`;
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
for (const radio of document.querySelectorAll('input[name="download-os"], input[name="linux-family"]')) {
  radio.addEventListener('change', () => { render(); pulse(); });
}
document.getElementById('copy-install-command').addEventListener('click', async () => {
  try {
    await navigator.clipboard.writeText(document.getElementById('install-command').textContent);
    text('copy-install-command', 'Скопировано');
    copyTimer = setTimeout(() => text('copy-install-command', 'Копировать'), 2000);
  } catch {
    text('copy-install-command', 'Выдели команду');
  }
});
const platform = navigator.userAgentData?.platform || navigator.platform || navigator.userAgent;
if (/linux/i.test(platform) && !/android/i.test(navigator.userAgent)) document.querySelector('input[name="download-os"][value="linux"]').checked = true;
render();
