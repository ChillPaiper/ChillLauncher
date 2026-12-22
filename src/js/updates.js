import { setText } from './i18n.js';
import { toast } from './toast.js';

const { invoke } = window.__TAURI__.core;
let latest = null;
let checking = null;
let installing = false;
let returnFocus = null;

export function initLauncherUpdates({ supported = true, version } = {}) {
  const modal = document.getElementById('modal-launcher-update');
  const check = document.getElementById('btn-check-launcher-update');
  const install = document.getElementById('launcher-update-install');
  const progress = document.getElementById('launcher-update-progress');
  const status = document.getElementById('launcher-update-status');
  const dismiss = document.getElementById('launcher-update-dismiss');
  if (!supported) {
    setText(document.getElementById('launcher-current-version'), version || '1.10.1', false);
    setText(check, 'Обновления через пакет Linux');
    check.disabled = true;
    document.getElementById('toggle-launcher-updates').disabled = true;
    setText(status, 'Linux-бета: для обновления установите новый пакет лаунчера. Игровые данные сохранятся.');
    return;
  }
  const close = () => {
    if (installing) return;
    if (dismiss.checked) {
      localStorage.setItem('chill_update_notices', 'false');
      document.getElementById('toggle-launcher-updates').checked = false;
    }
    modal.classList.add('hidden');
    returnFocus?.focus();
  };
  const show = () => {
    if (!latest?.available) return;
    returnFocus = document.activeElement;
    setText(document.getElementById('launcher-update-message'), `Ваша версия: ${latest.currentVersion}. Доступна новая версия: ${latest.release.version}. Рекомендуем обновиться.`);
    dismiss.checked = false;
    setText(progress, '');
    modal.classList.remove('hidden');
    install.focus();
  };
  const render = () => {
    if (latest) setText(document.getElementById('launcher-current-version'), latest.currentVersion, false);
    setText(check, checking ? 'Проверка...' : latest?.available ? 'Скачать обновление' : 'Проверить обновление');
    check.disabled = Boolean(checking) || installing;
  };
  const runCheck = async (manual = false) => {
    if (checking) return checking;
    checking = (async () => {
      try {
        latest = await invoke('check_launcher_update');
        setText(status, latest.available ? `Доступна версия ${latest.release.version}` : 'Установлена последняя версия.');
        if (latest.available && (manual || localStorage.getItem('chill_update_notices') !== 'false')) show();
      } catch (error) {
        if (String(error).includes('автообновления отключены')) {
          setText(status, String(error));
          if (manual) toast(String(error), 'info');
          return;
        }
        setText(status, 'Не удалось проверить обновления. Попробуйте позже.');
        if (manual) toast('Не удалось проверить обновления. Попробуйте позже.', 'error');
        console.warn('Launcher update check unavailable:', error);
      } finally {
        checking = null;
        render();
      }
    })();
    render();
    return checking;
  };
  check.addEventListener('click', () => runCheck(true));
  document.getElementById('launcher-update-close').addEventListener('click', close);
  document.getElementById('launcher-update-later').addEventListener('click', close);
  modal.addEventListener('click', event => { if (event.target === modal) close(); });
  modal.addEventListener('keydown', event => {
    if (event.key !== 'Tab') return;
    const controls = [...modal.querySelectorAll('button:not(:disabled), input:not(:disabled)')];
    const first = controls[0], last = controls.at(-1);
    if (!first) { event.preventDefault(); return; }
    if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); }
    else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
  });
  install.addEventListener('click', async () => {
    if (installing || !latest?.available) return;
    if (dismiss.checked) {
      localStorage.setItem('chill_update_notices', 'false');
      document.getElementById('toggle-launcher-updates').checked = false;
    }
    installing = true;
    modal.querySelectorAll('button, input').forEach(el => { el.disabled = true; });
    render();
    setText(progress, 'Загрузка обновления...');
    try {
      await invoke('install_launcher_update', { expectedVersion: latest.release.version });
    } catch (error) {
      setText(progress, 'Не удалось установить обновление. Проверьте соединение и попробуйте снова.');
      toast(`Ошибка обновления: ${error}`, 'error');
    } finally {
      installing = false;
      modal.querySelectorAll('button, input').forEach(el => { el.disabled = false; });
      render();
    }
  });
  window.__TAURI__.event.listen('launcher-update-progress', event => setText(progress, `Загрузка обновления: ${event.payload}%`));
  // Check on every start, including when notices are muted. Manual checks always remain available.
  runCheck();
}
