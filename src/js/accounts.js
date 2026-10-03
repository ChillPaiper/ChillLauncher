import { setText, setHTML } from './i18n.js';
import { toast } from './toast.js';
import { showConfirm } from './confirm.js';
const { invoke } = window.__TAURI__.core;

let accounts = [];
let activeAccountUUID = localStorage.getItem('active_account_uuid');

const btnPlay             = document.getElementById('btn-play');
const accountsList        = document.getElementById('accounts-list');
const modalAccounts       = document.getElementById('modal-accounts');
const btnCloseAccounts    = document.getElementById('modal-accounts-close');
const btnSwitchAccount    = document.getElementById('btn-switch-account');
const activeAccountCard   = document.getElementById('active-account');
const activeName          = document.getElementById('active-name');
const activeType          = document.getElementById('active-type');
const activeAvatar        = document.getElementById('active-avatar');
const avatarCache = {};

function attachAvatarFallbacks(root) {
  root.querySelectorAll('img[data-initials]').forEach(img => {
    img.addEventListener('error', () => {
      const fallback = document.createElement('div');
      fallback.className = 'avatar-initials';
      setText(fallback, img.dataset.initials || '');
      img.replaceWith(fallback);
    }, { once: true });
  });
}

export async function fetchAvatarHtml(acc) {
  if (!acc) return '';
  const initials = escHtml(acc.username.slice(0, 2).toUpperCase());

  if (avatarCache[acc.uuid]) {
    return `<img src="${avatarCache[acc.uuid]}" alt="${escHtml(acc.username)}" style="width:100%;height:100%;object-fit:cover;image-rendering:pixelated;" />`;
  }

  // 1. Check local custom skin
  try {
    const skin = await invoke('get_account_skin', { uuid: acc.uuid });
    if (skin && skin.data_url) {
      const img = new Image();
      img.src = skin.data_url;
      await new Promise(r => { img.onload = r; img.onerror = r; });
      if (img.naturalWidth) {
        const canvas = document.createElement('canvas');
        canvas.width = 32;
        canvas.height = 32;
        const ctx = canvas.getContext('2d');
        ctx.imageSmoothingEnabled = false;
        const uvScale = (img.naturalWidth || 64) / 64;
        ctx.drawImage(img, 8 * uvScale, 8 * uvScale, 8 * uvScale, 8 * uvScale, 0, 0, 32, 32);
        ctx.drawImage(img, 40 * uvScale, 8 * uvScale, 8 * uvScale, 8 * uvScale, 0, 0, 32, 32);
        const dataUrl = canvas.toDataURL();
        avatarCache[acc.uuid] = dataUrl;
        return `<img src="${dataUrl}" alt="${escHtml(acc.username)}" style="width:100%;height:100%;object-fit:cover;image-rendering:pixelated;" />`;
      }
    }
  } catch (_) {}

  // 2. Fallback to online avatar service with graceful initials fallback
  const avatarUrl = `https://mc-heads.net/avatar/${encodeURIComponent(acc.username)}/32`;
  const safeName = escHtml(acc.username);
  return `<img src="${avatarUrl}" alt="${safeName}" data-initials="${initials}" style="width:100%;height:100%;object-fit:cover;image-rendering:pixelated;" />`;
}

// ── Auth Forms logic ──────────────────────────────────────────
const msSection      = document.getElementById('panel-microsoft');
const elySection     = document.getElementById('panel-elyby');
const offlineSection = document.getElementById('panel-offline');

const btnMicrosoft   = document.getElementById('tab-microsoft');
const btnElyby       = document.getElementById('tab-elyby');
const btnOffline     = document.getElementById('tab-offline');

// Microsoft
const msStepInit     = document.getElementById('ms-step-init');
const msStepCode     = document.getElementById('ms-step-code');
const btnMsLogin     = document.getElementById('btn-ms-login');
const msUserCode     = document.getElementById('ms-user-code');
const msAuthUrl      = document.getElementById('ms-auth-url');
const btnCopyMsCode  = document.getElementById('btn-copy-ms-code');

// Ely.by
const elyEmail       = document.getElementById('ely-email');
const elyPassword    = document.getElementById('ely-password');
const btnElyLogin    = document.getElementById('btn-ely-login');
const btnElyBrowserLogin = document.getElementById('btn-ely-browser-login');
const elyBrowserStatus = document.getElementById('ely-browser-status');
const elyError       = document.getElementById('ely-error');

// Offline
const offlineUsername= document.getElementById('offline-nick');
const btnOfflineLogin= document.getElementById('btn-offline-add');
const offlineError   = document.getElementById('offline-error');

// Tabs
  btnMicrosoft.addEventListener('click', () => {
    msSection.classList.add('active');
    elySection.classList.remove('active');
    offlineSection.classList.remove('active');
    btnMicrosoft.classList.add('active');
    btnElyby.classList.remove('active');
    btnOffline.classList.remove('active');
  });
  
  btnElyby.addEventListener('click', () => {
    msSection.classList.remove('active');
    elySection.classList.add('active');
    offlineSection.classList.remove('active');
    btnElyby.classList.add('active');
    btnMicrosoft.classList.remove('active');
    btnOffline.classList.remove('active');
  });
  
  btnOffline.addEventListener('click', () => {
    msSection.classList.remove('active');
    elySection.classList.remove('active');
    offlineSection.classList.add('active');
    btnOffline.classList.add('active');
    btnElyby.classList.remove('active');
    btnMicrosoft.classList.remove('active');
  });

function resetMsUI() {
  if (msPollInterval) {
    clearTimeout(msPollInterval);
    msPollInterval = null;
  }
  msPollGeneration += 1;
  msStepInit.classList.remove('hidden');
  msStepCode.classList.add('hidden');
  setText(msUserCode, '——————');
  btnMsLogin.disabled = false;
}

function resetElyUI() {
  elyEmail.value = '';
  elyPassword.value = '';
  elyError.classList.add('hidden');
  elyBrowserStatus.classList.add('hidden');
}

// ── Microsoft Login ───────────────────────────────────────────
let msPollInterval = null;
let msPollGeneration = 0;

btnMsLogin.addEventListener('click', async () => {
  // Блокируем кнопку — предотвращаем двойной клик и параллельные интервалы
  if (btnMsLogin.disabled) return;
  btnMsLogin.disabled = true;

  try {
    const data = await invoke('microsoft_start_auth');
    if (data.user_code) {
      setText(msUserCode, data.user_code);
      // Set the real URL and auto-open the browser
      const authUrl = data.verification_uri || 'https://microsoft.com/devicelogin';
      msAuthUrl.href = authUrl;
      try {
        await invoke('open_url_cmd', { url: authUrl });
      } catch (openError) {
        console.warn('Could not open the Microsoft login page automatically:', openError);
        toast('Откройте ссылку Microsoft вручную.', 'warning');
      }
      msStepInit.classList.add('hidden');
      msStepCode.classList.remove('hidden');

      let pollDelayMs = Math.max(1000, (data.interval || 5) * 1000);
      // Остановить предыдущий интервал если был
      if (msPollInterval) clearTimeout(msPollInterval);

      // Рассчитать время истечения device_code
      const expiresAt = Date.now() + (data.expires_in || 900) * 1000;

      const pollGeneration = ++msPollGeneration;
      const poll = async () => {
        if (pollGeneration !== msPollGeneration) return;

        // Прекратить опрос если device_code истёк
        if (Date.now() > expiresAt) {
          btnMsLogin.disabled = false;
          toast('Время авторизации истекло. Попробуйте снова.', 'error');
          resetMsUI();
          return;
        }

        let continuePolling = true;
        try {
          const res = await invoke('microsoft_poll_auth', { deviceCode: data.device_code });
          if (res?.poll_status === 'slow_down') {
            pollDelayMs += 5000;
          } else if (res) {
            continuePolling = false;
            msPollGeneration += 1;
            msPollInterval = null;
            btnMsLogin.disabled = false;
            await invoke('save_account', { account: res });
            await loadAccounts();
            setActiveAccount(res.uuid);
            closeAccountsModal();
            toast(`Вошёл как ${res.username} (Microsoft)`, 'success');
          }
        } catch (e) {
          if (e !== "authorization_pending") {
            continuePolling = false;
            btnMsLogin.disabled = false;
            toast('Ошибка: ' + e, 'error');
            resetMsUI();
          }
        } finally {
          if (continuePolling && pollGeneration === msPollGeneration) {
            msPollInterval = setTimeout(poll, pollDelayMs);
          }
        }
      };
      msPollInterval = setTimeout(poll, pollDelayMs);
    } else {
      btnMsLogin.disabled = false;
    }
  } catch (e) {
    btnMsLogin.disabled = false;
    toast('Ошибка: ' + e, 'error');
  }
});

btnCopyMsCode.addEventListener('click', () => {
  navigator.clipboard.writeText(msUserCode.textContent);
  toast('Код скопирован!', 'info');
});

// ── Ely.by Login ──────────────────────────────────────────────
btnElyBrowserLogin.addEventListener('click', async () => {
  if (btnElyBrowserLogin.disabled) return;
  btnElyBrowserLogin.disabled = true;
  elyError.classList.add('hidden');
  elyBrowserStatus.classList.remove('hidden');
  try {
    const account = await invoke('elyby_browser_login');
    await loadAccounts();
    setActiveAccount(account.uuid);
    closeAccountsModal();
    toast(`Вошёл как ${account.username} (Ely.by)`, 'success');
  } catch (error) {
    setText(elyError, typeof error === 'string' ? error : 'Ошибка входа через браузер');
    elyError.classList.remove('hidden');
  } finally {
    btnElyBrowserLogin.disabled = false;
    elyBrowserStatus.classList.add('hidden');
  }
});

btnElyLogin.addEventListener('click', async () => {
  const user = elyEmail.value.trim();
  const pass = elyPassword.value;
  if (!user || !pass) {
    setText(elyError, 'Введите логин и пароль');
    elyError.classList.remove('hidden');
    return;
  }
  
  btnElyLogin.disabled = true;
  elyError.classList.add('hidden');
  
  try {
    const res = await invoke('elyby_login', { username: user, password: pass });
    await invoke('save_account', { account: res });
    await loadAccounts();
    setActiveAccount(res.uuid);
    closeAccountsModal();
    toast(`Вошёл как ${res.username} (Ely.by)`, 'success');
  } catch (e) {
    setText(elyError, typeof e === 'string' ? e : 'Ошибка авторизации');
    elyError.classList.remove('hidden');
  } finally {
    btnElyLogin.disabled = false;
  }
});

// ── Offline Login ─────────────────────────────────────────────
btnOfflineLogin.addEventListener('click', async () => {
  const name = offlineUsername.value.trim();
  if (name.length < 3) {
    setText(offlineError, 'Ник должен быть не короче 3 символов');
    offlineError.classList.remove('hidden');
    return;
  }

  try {
    // UUID генерируется на бэкенде по стандартной формуле Mojang (UUID v3 от "OfflinePlayer:<nick>")
    // Это детерминированный UUID — одно имя = один UUID на всех серверах
    const account = await invoke('create_offline_account', { nickname: name });
    await invoke('save_account', { account });
    await loadAccounts();
    setActiveAccount(account.uuid);
    closeAccountsModal();
    offlineUsername.value = '';
    toast(`Вошёл как ${name} (Offline)`, 'success');
  } catch (e) {
    setText(offlineError, typeof e === 'string' ? e : 'Ошибка создания аккаунта');
    offlineError.classList.remove('hidden');
  }
});

offlineUsername.addEventListener('input', () => {
  offlineError.classList.add('hidden');
});

// ── UI Events ─────────────────────────────────────────────────
btnSwitchAccount.addEventListener('click', (event) => {
  event.stopPropagation();
  openAccountsModal();
});
activeAccountCard.addEventListener('click', (event) => {
  if (event.target.closest('#active-avatar')) return;
  openAccountsModal();
});
activeAccountCard.addEventListener('keydown', (event) => {
  if (event.target !== activeAccountCard || !['Enter', ' '].includes(event.key)) return;
  event.preventDefault();
  openAccountsModal();
});
btnCloseAccounts.addEventListener('click', closeAccountsModal);
modalAccounts.addEventListener('click', e => {
  if (e.target === modalAccounts) closeAccountsModal();
});

function openAccountsModal() {
  modalAccounts.classList.remove('hidden');
  renderAccountsList();
}

function closeAccountsModal() {
  modalAccounts.classList.add('hidden');
  resetMsUI();
  resetElyUI();
}

// ── Render accounts ───────────────────────────────────────────
async function renderAccountsList() {
  if (accounts.length === 0) {
    setHTML(accountsList, `
      <div class="no-accounts">
        <svg width="32" height="32" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><circle cx="12" cy="8" r="4"/><path d="M4 20c0-4 3.6-7 8-7s8 3 8 7"/></svg>
        <div>Нет аккаунтов</div>
      </div>`);
    return;
  }

  const itemsHtml = await Promise.all(accounts.map(async acc => {
    const isActive = acc.uuid === activeAccountUUID;
    const safeType = ['microsoft', 'offline', 'elyby'].includes(acc.type) ? acc.type : 'offline';
    const typeLabel = { microsoft: 'Microsoft', offline: 'Offline', elyby: 'Ely.by' }[safeType];
    const typeClass = `type-${safeType}`;
    const safeUuid = escHtml(acc.uuid);
    const avatarHtml = await fetchAvatarHtml(acc);

    return `
      <div class="account-item ${isActive ? 'active' : ''}" data-uuid="${safeUuid}">
        <div class="account-avatar">${avatarHtml}</div>
        <div class="account-item-info">
          <div class="account-item-name">${escHtml(acc.username)}</div>
          <div class="account-item-type ${typeClass}">${typeLabel}</div>
        </div>
        <div class="account-item-actions" style="opacity: 1; display: flex; align-items: center; gap: 6px;">
          <button class="btn-delete" data-uuid="${safeUuid}" title="Выйти (Удалить)">
            <span>Выйти</span>
            <span class="action-sticker action-sticker-delete" aria-hidden="true"></span>
          </button>
        </div>
      </div>`;
  }));

  setHTML(accountsList, itemsHtml.join(''));
  attachAvatarFallbacks(accountsList);

  // Click to select
  accountsList.querySelectorAll('.account-item').forEach(el => {
    el.addEventListener('click', e => {
      if (e.target.closest('.btn-delete')) return;
      setActiveAccount(el.dataset.uuid);
      closeAccountsModal();
    });
  });

  // Delete buttons
  accountsList.querySelectorAll('.btn-delete').forEach(btn => {
    btn.addEventListener('click', async () => {
      const uuid = btn.dataset.uuid;
      const acc = accounts.find(a => a.uuid === uuid);
      const name = acc?.username || 'аккаунт';
      const confirmed = await showConfirm({
        title: 'Удаление аккаунта',
        message: `Вы действительно хотите удалить аккаунт <b data-i18n-ignore>${escHtml(name)}</b>?`,
        confirmText: 'Удалить',
        cancelText: 'Отмена',
        danger: true,
      });
      if (!confirmed) return;

      await invoke('remove_account', { uuid });
      if (activeAccountUUID === uuid) {
        activeAccountUUID = null;
        localStorage.removeItem('active_account_uuid');
        updateActiveBadge(null);
      }
      await loadAccounts();
      renderAccountsList();
      toast('Аккаунт удалён (Выход выполнен)', 'info');
    });
  });
}

// ── Set active account ────────────────────────────────────────
function setActiveAccount(uuid) {
  activeAccountUUID = uuid;
  localStorage.setItem('active_account_uuid', uuid);
  const acc = accounts.find(a => a.uuid === uuid);
  updateActiveBadge(acc);
  renderAccountsList();
  btnPlay.disabled = !acc;
  window.dispatchEvent(new CustomEvent('account-changed', { detail: acc }));
}

export async function refreshActiveAccountAvatar() {
  const acc = getActiveAccount();
  if (acc) {
    delete avatarCache[acc.uuid];
    await updateActiveBadge(acc);
    renderAccountsList();
  }
}

async function updateActiveBadge(acc) {
  if (!acc) {
    setText(activeName, "Нет аккаунта");
    setText(activeType, "—");
    activeType.className = "account-type";
    setHTML(activeAvatar, `<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="8" r="4"/><path d="M4 20c0-4 3.6-7 8-7s8 3 8 7"/></svg>`);
    return;
  }

  const safeType = ['microsoft', 'offline', 'elyby'].includes(acc.type) ? acc.type : 'offline';
  const typeLabel = { microsoft: "Microsoft", offline: "Offline", elyby: "Ely.by" }[safeType];
  setText(activeName, acc.username, false);
  setText(activeType, typeLabel);
  activeType.className = `account-type type-${safeType}`;
  setHTML(activeAvatar, await fetchAvatarHtml(acc));
  attachAvatarFallbacks(activeAvatar);
}

// ── Load accounts from backend ────────────────────────────────
export async function loadAccounts() {
  try {
    const raw = await invoke("list_accounts");
    accounts = Array.isArray(raw) ? raw : [];
  } catch (error) {
    console.error('Failed to load accounts:', error);
    toast(`Не удалось загрузить аккаунты: ${String(error)}`, 'error');
    accounts = [];
  }
}

export async function initAccounts() {
  await loadAccounts();
  const saved = localStorage.getItem('active_account_uuid');
  if (saved && accounts.find(a => a.uuid === saved)) {
    setActiveAccount(saved);
  } else if (accounts.length > 0) {
    // Auto-select first available account so play button is always ready
    setActiveAccount(accounts[0].uuid);
  } else {
    btnPlay.disabled = true;
    updateActiveBadge(null);
  }
}

// ── Utility ───────────────────────────────────────────────────
function escHtml(str) {
  if (typeof str !== 'string') return '';
  return str
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function getActiveAccount() {
  if (!activeAccountUUID) return null;
  return accounts.find(a => a.uuid === activeAccountUUID) || null;
}

