// UI only. The Rust bridge validates actions and sends them via the user's OpenSSH client.
import { setupCustomSelect } from './custom-select.js';
import { riseIn } from './motion.js';
import { showConfirm } from './confirm.js';
import { getActiveAccount } from './accounts.js';
import { createFileBrowser } from './chillserver-files.js';
import { t, setText, getLanguage } from './i18n.js';

const { invoke } = window.__TAURI__.core;
const $ = id => document.getElementById('cs-' + id);
const page = document.getElementById('modal-chill');
const storeKey = 'chillserver.hosts.v1';
const states = {ready:'Работает', starting:'Запускается', stopped:'Остановлен', stopping:'Сохраняется'};
const engines = {paper:'Paper', purpur:'Purpur', vanilla:'Vanilla'};
const networks = {
  local: 'Этот мир виден только на сервере. Выбери способ подключения в настройках, чтобы пригласить друзей.',
  lan: 'Открой «Сетевая игра» в той же домашней сети или введи адрес вручную.',
  rooms: 'Отправь друзьям код. В ChillLauncher они откроют «Комнаты» → «Войти по коду». Сервер появится в сетевой игре.',
  public: 'Игроки подключаются по внешнему IP или домену. Сервер слушает все сетевые интерфейсы. Проверь доступ к порту Minecraft.'
};
const netTitles = {local:'Только на хосте', lan:'Локальная сеть', rooms:'Через комнаты', public:'Публичный адрес'};
const networkOf = settings => settings.network === 'tickets' ? 'rooms' : settings.network;
const uiLocale = () => {
  const lang = getLanguage();
  return lang === 'en' ? 'en-US' : lang === 'sr' ? 'sr-Latn-RS' : lang === 'sr-cyrl' ? 'sr-Cyrl-RS' : 'ru-RU';
};
const grace = 180000;
let awayUntil = 0, awayTimer;
const needsUpdate = () => !$('upgrade').hidden;
const loginHint = 'Пароль остаётся в памяти. Через 3 минуты вне раздела «Сервер» потребуется новый вход.';
const animate = block => riseIn([...block.children],{step:38, distance:10});
const validHost = h => typeof h === 'string' && h.length <= 128 &&
  /^(?:[A-Za-z0-9_][a-zA-Z0-9_.-]*@)?[a-zA-Z0-9][a-zA-Z0-9_.-]*(?::[0-9]{1,5})?$/.test(h);
const el = (tag, text, cls) => {
  const node = document.createElement(tag);
  node.textContent = text;
  if (cls) node.className = cls;
  return node;
};
const button = (label, action, disabled = false, cls = 'btn-secondary') => {
  const node = el('button', label, 'btn btn-sm ' + cls);
  node.type = 'button';
  node.disabled = disabled;
  node.addEventListener('click', action);
  return node;
};
function row(label, detail, ...buttons) {
  const line = el('div', '', 'cs-line');
  const body = el('div', '', 'cs-info');
  body.setAttribute('data-i18n-ignore', '');
  body.append(el('strong',label), el('span',detail,'hint'));
  line.append(body,...buttons);
  return line;
}
let host = '', name = '', status = null, tab = '', creating = false, busy = false;
let generation = 0, pollTimer, polling = false, paused = false, cursor = null;
let lostConnection = false;
let files;
const visible = () => !page.classList.contains('hidden');
const stopped = () => status?.process.state === 'stopped';

let noticeTimer, byPassword = true;
const notice = (text = '', kind = 'info') => {
  clearTimeout(noticeTimer);
  const localized = text ? t(text) : '';
  const login = !$('welcome').hidden;
  $('response').textContent = login && kind !== 'busy' ? localized : '';
  $('response').dataset.kind = kind;
  $('notice').textContent = login ? '' : localized;
  $('notice').dataset.kind = kind;
  $('notice').hidden = !localized || login;
  if (localized && kind === 'info') noticeTimer = setTimeout(() => notice(), 5500);
};
function authMode(password) {
  const changed = byPassword !== password;
  byPassword = password;
  $('by-password').classList.toggle('active', password);
  $('by-key').classList.toggle('active', !password);
  $('by-password').setAttribute('aria-pressed',String(password));
  $('by-key').setAttribute('aria-pressed',String(!password));
  $('secret').hidden = $('password').disabled = !password;
  $('password').value = '';
  $('auth-note').textContent = t(password
    ? loginHint
    : 'Будет использован ключ OpenSSH с этого компьютера. Для ключа с паролем нужен ssh-agent.');
  if (changed) riseIn([$('secret'), $('auth-note'), $('connect')],{step:30,distance:7});
  notice();
}
function clearTicket() {
  $('invitation').hidden = true;
  setText(page.querySelector('[data-act=invite]'), 'Код комнаты');
  $('ticket').value = '';
  $('fingerprint').textContent = '';
}
function clearTerminal() {
  $('output').textContent = '';
  $('command').value = '';
  cursor = null;
  paused = false;
  setText($('pause'), 'Пауза');
}
function resetSession() {
  clearTimeout(awayTimer);
  awayUntil = 0;
  generation++;
  busy = false;
  $('connection').inert = $('work').inert = $('welcome').inert = false;
  $('deb').disabled = false;
  $('admin').value = '';
  $('current').textContent = '';
  $('world').replaceChildren();
  $('players').replaceChildren();
  $('whitelist').value = '';
  $('address').textContent = '';
  resetPlugins();
  files.reset();
  invoke('chill_disconnect').catch(() => {});
  $('password').value = '';
  lostConnection = false;
  clearTicket();
  clearTerminal();
  clearTimeout(pollTimer);
  $('plugins').replaceChildren();
  $('backups').replaceChildren();
  $('query').value = '';
  host = name = tab = '';
  status = null;
  creating = false;
  $('refresh').hidden = false;
  $('host').value = '';
  $('welcome').hidden = false;
  $('work').hidden = $('connection').hidden = true;
  $('scroll').scrollTop = 0;
  notice();
}
function targets() {
  try {
    const saved = JSON.parse(localStorage.getItem(storeKey) || '[]');
    return Array.isArray(saved) ? saved.filter(validHost) : [];
  } catch { return []; }
}
function remember(entries) {
  localStorage.setItem(storeKey, JSON.stringify(entries));
  renderSaved();
}
function renderSaved() {
  const saved = targets();
  $('saved').replaceChildren(...saved.map(h => {
    const secret = localStorage.getItem(storeKey + ':' + h) === 'password';
    return row(h, t(secret ? 'Пароль' : 'Ключ SSH'),
      button(t(secret ? 'Ввести пароль' : 'Подключиться'), () => {
        authMode(secret);
        $('host').value = h;
        if (secret) $('password').focus();
        else connect(h);
      }),
      button(t('Забыть'), () => {
        localStorage.removeItem(storeKey + ':' + h);
        remember(saved.filter(other => other !== h));
      },false,'btn-ghost'));
  }));
}

async function remote(action, options = {}, target = name, auth = {}) {
  const epoch = generation;
  const result = await invoke('chill_manage', {
    host, name:target, action, options, operationId:crypto.randomUUID(), ...auth
  });
  // An old connection may finish after a host switch or window close.
  if (generation !== epoch) throw new Error('Вкладка уже закрыта');
  return result;
}
async function run(label, task) {
  if (busy) return;
  busy = true;
  const epoch = generation;
  const active = document.activeElement;
  $('connection').inert = $('work').inert = $('welcome').inert = true;
  $('deb').disabled = true;
  notice(label, 'busy');
  try {
    const message = await task();
    if (epoch === generation) notice(message);
  } catch (e) {
    if (epoch === generation) {
      notice(String(e), 'error');

    }
  } finally {
    if (epoch !== generation) return;
    busy = false;
    $('connection').inert = $('work').inert = $('welcome').inert = false;
    $('deb').disabled = false;
    if (epoch === generation && visible()) {
      if (active instanceof HTMLElement && !active.closest('[hidden]')) active.focus({preventScroll:true});
      schedulePoll();
    }
  }
}

function installPrompt(h) {
  const box = $('setup');
  $('target').textContent = h;
  $('admin-label').hidden = h.startsWith('root@');
  $('admin').value = '';
  box.returnValue = '';
  return new Promise(resolve => {
    box.addEventListener('close', () => {
      const value = $('admin').value;
      $('admin').value = '';
      resolve(box.returnValue === 'install' && visible() ? value : null);
    }, {once:true});
    box.showModal();
  });
}

async function provision(h, password = null) {
  const epoch = generation;
  let sudoPassword = await installPrompt(h);
  if (sudoPassword === null || epoch !== generation) return false;
  const install = trustFingerprint => invoke('chill_install_host', {host:h, confirm:true, password, trustFingerprint, sudoPassword});
  try {
    notice(t('Устанавливаем ChillServer на') + ' ' + h + '…','busy');
    try { await install(null); }
    catch (e) {
      const trust = await trustHost(e, h, epoch);
      if (!trust) return false;
      await install(trust);
    }
    return epoch === generation;
  } finally {
    sudoPassword = password = null;
  }
}
async function trustHost(error,h,epoch) {
  const trust = /^SSH_TRUST (SHA256:[a-zA-Z0-9+/]{43})$/.exec(String(error));
  if (!trust || epoch !== generation) throw error;
  return await ask('Первое подключение', t('Сверь отпечаток ключа хоста') + ' <strong data-i18n-ignore>' + h +
    '</strong> ' + t('перед входом.') + '<br><br><strong data-i18n-ignore>' + trust[1] + '</strong>', 'Доверять и войти') ? trust[1] : null;
}
async function upgrade() {
  if (!await provision(host)) return false;
  await populate(await remote('list',{},''),name);
  if (needsUpdate()) throw new Error('Служба ещё не обновилась. Проверь, что все миры остановлены.');
  return true;
}
function connect(address, install = false) {
  const h = address.trim();
  if (!validHost(h)) {
    notice('Укажи профиль OpenSSH или адрес вида alex@192.168.1.20.', 'error');
    return;
  }
  $('host').value = h;
  host = h;
  return run('', async () => {
    const epoch = generation;
    let password = byPassword ? $('password').value : null;
    $('password').value = '';
    const trigger = install ? $('deploy') : $('connect');
    trigger.textContent = t(install ? 'Устанавливаем…' : 'Подключаемся…');
    let list;
    try {
      await invoke('chill_disconnect');
      if (epoch !== generation) return;
      if (install) {
        if (!await provision(h,password)) return;
        list = await remote('list',{},'');
      } else {
        try {
          list = await remote('list',{},'',{password});
        } catch (e) {
          const trust = await trustHost(e,h,epoch);
          if (!trust) return;
          list = await remote('list',{},'',{password, trustFingerprint:trust});
        }
      }
    } finally {
      password = null;
      setText(trigger, install ? 'Установить на хост' : 'Подключиться');
    }
    localStorage.setItem(storeKey + ':' + h, byPassword ? 'password' : 'key');
    remember([h,...targets().filter(v => v !== h)]);
    $('current').textContent = h;
    $('welcome').hidden = true;
    $('work').hidden = $('connection').hidden = false;
    await populate(list);
    riseIn([$('current').parentElement,$('top'),$('tabs')],{step:35,distance:8});
  });
}
async function populate(list, preferred = '') {
  const version = (list[0] || await remote('status',{},'')).service_version || '';
  $('upgrade').hidden = /^[1-9]\d*\.\d+\.\d+/.test(version) && !/^1\.0\.0-/.test(version);
  $('world').replaceChildren(...list.map(s => new Option((s.state === 'ready' ? '✓ ' : '') + s.name, s.name)));
  const selected = list.find(s => s.name === preferred) || list.find(s => s.state === 'ready') || list[0];
  $('top').hidden = !selected;
  if (!selected) {
    status = null;
    name = '';
    openSettings(true);
    return;
  }
  await selectWorld(selected.name);
}
async function selectWorld(next) {
  resetPlugins();
  files.reset();
  name = next;
  status = null;
  $('world').value = next;
  $('tabs').hidden = true;
  $('state').textContent = '';
  showPane('');
  clearTerminal();
  $('plugins').replaceChildren();
  $('backups').replaceChildren();
  $('query').value = '';
  await refresh();
  showPane('overview');
}
async function refresh() {
  status = await remote('status');
  paintStatus();
}
function showPane(target) {
  clearTimeout(pollTimer);
  cancelSearch();
  clearTicket();
  const changed = target !== tab;
  tab = target;
  $('tabs').hidden = !name || !status || creating;
  for (const pane of page.querySelectorAll('[data-pane]')) pane.hidden = pane.dataset.pane !== target;
  for (const link of $('tabs').querySelectorAll('[data-tab]')) {
    link.classList.toggle('active',link.dataset.tab === target);
    if (link.dataset.tab === target) link.setAttribute('aria-current','page');
    else link.removeAttribute('aria-current');
  }
  $('scroll').scrollTop = 0;
  if (changed && target) animate(page.querySelector('[data-pane="' + target + '"]'));
  schedulePoll();
}
function roomRoute(room) {
  const message = {
    private: 'Координатор получил внутренний адрес. Вход из другой сети может не работать. Проверь VPN на сервере.',
    missing: 'Адрес не зарегистрирован. Проверь доступ к координатору по UDP на порту 3480.',
    public: 'Внешний адрес зарегистрирован.',
    direct: 'Внешний адрес зарегистрирован через домашнюю сеть.',
  }[room?.route];
  if (typeof message !== 'string') return '';
  return Number.isInteger(room.direct_peers) && room.direct_peers >= 0
    ? t(message) + ' ' + t('Прямых соединений') + ' · ' + room.direct_peers : t(message);
}

function paintStatus() {
  lostConnection = false;
  const {server,process,installation,memory,lan_ip,cpu_available} = status;
  const s = server.settings;
  const idle = stopped(), online = process.state === 'ready';
  const net = networkOf(s);
  const title = (online ? '✓ ' : '') + name;
  const selected = $('world').selectedOptions[0];
  if (selected && selected.text !== title) selected.text = title;
  setText($('state'), states[process.state] || process.state);
  $('state').dataset.state = process.state;
  const show = (action, show) => page.querySelector('[data-act="' + action + '"]').hidden = !show;
  show('install',idle && !installation);
  show('eula', idle && installation && !server.eula_accepted);
  $('read-eula').hidden = server.eula_accepted;
  show('start', idle && installation && server.eula_accepted);
  setText(page.querySelector('[data-act=start]'), needsUpdate() && net === 'rooms' ? 'Обновить и запустить' : 'Запустить');
  show('restart', online);
  show('stop', online || process.state === 'starting');
  show('invite', online && net === 'rooms');
  if (!online || net !== 'rooms') clearTicket();
  show('lan', s.network === 'local' && (online || idle));
  page.querySelector('[data-act="backup"]').disabled = !idle;
  $('send').querySelector('button').disabled = $('command').disabled = !online;
  const unitMiB = t('МиБ');
  $('metrics').replaceChildren(...[
    ['Ядро', (engines[server.engine] || server.engine) + ' ' + server.version],
    ['Память', s.heap_mib + ' ' + unitMiB],
    ['CPU', s.cpu || (cpu_available ? t('Авто') + ' · ' + cpu_available : t('Авто'))],
    ['Обзор и симуляция', s.view_distance + ' / ' + s.simulation_distance]
  ].map(([label, value]) => {
    const item = el('div','');
    const lbl = el('span','');
    setText(lbl, label);
    item.append(lbl, el('strong',value));
    return item;
  }));
  $('summary').textContent = [
    installation ? 'Java ' + installation.java_major : t('Ядро ещё не установлено'),
    t(s.online_mode ? 'Лицензия' : 'Пиратский'),
    t('Мест') + ' · ' + s.max_players,
    memory?.available_mib != null ? t('Свободно') + ' ' + memory.available_mib + ' ' + unitMiB : '',
    server.eula_accepted ? '' : t('Ожидается принятие EULA')
  ].filter(Boolean).join(' · ');
  const address = net === 'lan' ? process.address || (lan_ip && lan_ip + ':' + s.port) : '';
  $('access-title').textContent = t(netTitles[net]) + (net === 'public' ? ' · ' + t('порт') + ' ' + s.port : '');
  $('address-row').hidden = !address;
  $('lan-preview').hidden = s.network !== 'local' || !lan_ip;
  $('lan-preview').textContent = lan_ip ? t('Адрес после открытия в локальной сети') + ' · ' + lan_ip + ':' + s.port : '';
  $('address').textContent = address || '';
  $('network-info').textContent = [t(networks[net]), ...(process.warnings || []), process.room?.error, process.last_exit && process.last_exit !== 'exit status: 0' && t('Последнее завершение') + ' · ' + process.last_exit].filter(Boolean).join(' ');
  const route = net === 'rooms' && roomRoute(process.room);
  if (route) $('network-info').append(document.createElement('br'), route);
  $('players').replaceChildren(...s.whitelist.map(n => el('span',n)));
  if (s.whitelist_enabled === false) $('players').textContent = t(net === 'rooms' ? 'Войти может любой, у кого есть код комнаты.' : 'Белый список выключен. Войти может любой, кто видит сервер.');
  else if (!s.whitelist.length) $('players').textContent = t('Список пуст. Добавь игроков в настройках, чтобы разрешить вход.');
}

function describeSettings() {
  const net = $('network').value;
  $('ip-wrap').hidden = net !== 'lan';
  $('count').max = net === 'rooms' ? 253 : 255;
  setText($('net-note'), net === 'rooms' ? 'После запуска нажми «Код комнаты». Друзья смогут войти по нему через ChillLauncher.' : networks[net]);
  $('allowed').hidden = !$('restrict').checked;
  setText($('restrict-note'), $('restrict').checked ? 'В мир могут войти только игроки из списка.'
    : net === 'rooms' ? 'Войти сможет любой, у кого есть код комнаты.' : 'Сервер доступен всем, кто знает адрес.');
  setText($('engine-note'), $('engine').value === 'vanilla'
    ? 'Официальное ядро Mojang без плагинов. Начни с 2048 МиБ и оставь запас для Java.'
    : 'Для 1–2 игроков начни с 1536 МиБ. На слабом ПК уменьши обзор и симуляцию чанков.');
}
async function versions() {
  const engine = $('engine').value;
  const field = $('version');
  const epoch = generation;
  try {
    const choices = await remote('versions',{engine},'');
    if (generation !== epoch || !creating || $('engine').value !== engine) return;
    const selected = field.value;
    const options = [...new Set([selected,...choices])];
    field.replaceChildren(...options.map(v => new Option(v,v)));
    field.value = selected;
  } catch {
    // Offline version catalogs do not prevent entering a known version manually.
  }
}
function openSettings(fresh) {
  creating = fresh;
  const s = fresh ? {} : status.server.settings;
  const locked = !fresh && !stopped();
  setText($('form-title'), fresh ? 'Новый сервер' : 'Настройки мира');
  setText($('edit-hint'), locked ? 'Чтобы изменить настройки, сначала останови сервер на вкладке «Обзор».'
    : fresh ? 'Имя от 1 до 32 символов. Начни с маленькой латинской буквы. Допускаются цифры, дефис и подчёркивание.'
    : 'Для другого ядра или версии создай отдельный мир. Настройки применятся при следующем запуске.');
  $('editable').disabled = locked;
  $('name').disabled = $('engine').disabled = $('version').disabled = !fresh;
  $('name').value = fresh ? '' : name;
  $('engine').value = fresh ? 'paper' : status.server.engine;
  const version = fresh ? '1.21.11' : status.server.version;
  $('version').replaceChildren(new Option(version,version));
  $('network').disabled = $('online').disabled = locked;
  $('heap').value = s.heap_mib ?? 1536;
  $('cpu').value = s.cpu ?? 0;
  $('count').value = s.max_players ?? 2;
  $('view').value = s.view_distance ?? 6;
  $('sim').value = s.simulation_distance ?? 4;
  $('port').value = s.port ?? 25565;
  const net = networkOf(s) ?? 'rooms';
  const network = $('network');
  network.querySelector('[data-legacy]')?.remove();
  // Keep old local-only worlds private until their owner chooses a different access mode.
  if (net === 'lan' || net === 'local') {
    const current = new Option(netTitles[net],net);
    current.dataset.legacy = '';
    current.hidden = true;
    network.add(current);
  }
  network.value = net;
  $('ip').value = s.lan_ip || '';
  $('whitelist').value = fresh ? getActiveAccount()?.username || '' : s.whitelist.join(', ');
  $('online').value = String(s.online_mode ?? true);
  $('restrict').checked = s.whitelist_enabled ?? true;
  $('remove').hidden = fresh || locked;
  setText($('apply'), fresh ? 'Создать и установить' : 'Сохранить настройки');
  $('create-only').hidden = !fresh;
  $('cancel').hidden = !status;
  $('top').hidden = fresh;
  $('refresh').hidden = fresh;
  describeSettings();
  showPane('config');
  if (fresh) versions();
}
function cancelEdit() {
  creating = false;
  $('refresh').hidden = $('top').hidden = false;
  showPane('overview');
}
function saveSettings(install) {
  const net = $('network').value;
  const settings = {
    heap: +$('heap').value, cpu: +$('cpu').value, port: +$('port').value,
    network:net, whitelist_enabled:$('restrict').checked, online_mode:$('online').value === 'true', view_distance:+$('view').value,
    simulation_distance:+$('sim').value, max_players:+$('count').value,
    whitelist:$('whitelist').value.split(/[,\s]+/).filter(Boolean)
  };
  if (net === 'lan') settings.lan_ip = $('ip').value.trim() || '0.0.0.0';

  return run(creating ? 'Создаём сервер…' : 'Сохраняем настройки…', async () => {
    if (needsUpdate()) {
      // Preserve the draft while replacing the old service.
      if (!await provision(host)) return;
      $('upgrade').hidden = true;
    }
    if (settings.whitelist_enabled && !settings.whitelist.length && !await ask('Оставить список пустым?', 'Никто не сможет войти, пока ты не добавишь ник в белый список.', 'Оставить пустым')) return;
    if (!creating) {
      const result = await remote('set',{settings});
      await refresh();
      cancelEdit();
      return [result.auto_backup ? 'Настройки сохранены. Перед сменой типа создана копия мира.' : 'Настройки сохранены.', ...(result.warnings || [])].join(' ');
    }
    const next = $('name').value.trim();
    const result = await remote('create',{engine:$('engine').value, version:$('version').value.trim(),settings},next);
    creating = false;
    $('refresh').hidden = false;
    await populate(await remote('list',{},''),next);
    paintStatus();
    if (install) {
      notice('Мир создан. Загружаем ядро и Java на хост…','busy');
      await remote('install');
      await refresh();
    }
    return [t(install ? 'Сервер установлен. Прочитай EULA перед первым запуском.' : 'Сервер создан. Для запуска установи ядро и Java.'), ...(result.warnings || [])].join(' ');
  });
}

function ask(title, message, confirmText, danger = false) {
  const epoch = generation;
  return showConfirm({title: t(title), message: t(message), confirmText: t(confirmText), danger}).then(ok => ok && visible() && epoch === generation);
}
const pending = {
  install:'Загружаем ядро и Java…', start:'Запускаем мир…', stop:'Сохраняем мир…',
  restart:'Перезапускаем мир…', invite:'Получаем код…', rotate:'Меняем код…', eula:'Сохраняем согласие…',
  delete:'Перемещаем в корзину…', backup:'Проверяем файлы и создаём копию…', lan:'Настраиваем подключение по локальной сети…'
};
function perform(action) {
  return run(pending[action], async () => {
    const options = {};
    if (action === 'start' && needsUpdate() && networkOf(status.server.settings) === 'rooms') {
      const previous = name;
      if (!await upgrade() || name !== previous || !stopped()) return;
      notice(pending.start,'busy');
    }
    if (action === 'delete') {
      if (!stopped() || !status.server.server_id || !/^[a-z][a-z0-9_-]{0,31}$/.test(name)) throw new Error(t('Проверь выбранный сервер и останови его.'));
      if (!await ask('Удалить сервер «' + name + '»?', 'Мир, настройки и резервные копии перейдут в корзину. Имя можно будет использовать снова. Для восстановления выполни chillctl trash и chillctl undelete с ID сервера.', 'В корзину', true)) return;
      const result = await remote('delete',{confirm:true,server_id:status.server.server_id});
      status = null;
      name = '';
      await populate(await remote('list',{},''));
      return t('Сервер в корзине. Восстановление — chillctl undelete') + ' ' + result.server_id;
    }
    if (action === 'invite' || action === 'rotate') {
      const rotate = action === 'rotate';
      if (!rotate && !$('invitation').hidden) { clearTicket(); return; }
      if (rotate && !await ask('Сменить код комнаты?', 'Друзья отключатся. Чтобы вернуться, им понадобится новый код.', 'Сменить код', true)) return;
      clearTicket();
      const r = await remote('invite',rotate ? {ack_ip:true,rotate:true} : {ack_ip:true});
      if (!r.code) throw new Error('Не удалось получить код. Проверь состояние сервера.');
      if (!r.persistent) throw new Error('Для постоянного кода обнови ChillServer на Debian до 1.0.0.');
      $('ticket').value = r.code;
      $('fingerprint').textContent = t('Отпечаток ключа') + ' · ' + r.fingerprint + '  ·  ' + t('Передавай код только друзьям. При подключении виден твой IP.');
      $('invitation').hidden = false;
      setText(page.querySelector('[data-act=invite]'), 'Скрыть код');
      riseIn([$('invitation')]);
      return;
    }
    if (action === 'eula') {
      if (!await ask('Принять Minecraft EULA?', 'Подтверждай только после прочтения условий Minecraft EULA через кнопку «Читать EULA». Ты принимаешь их для выбранного сервера.', 'Принимаю')) return;
      options.accept = true;
    }
    if (action === 'lan') {
      if (!await ask('Открыть доступ по локальной сети?', 'Работающий мир сохранится и перезапустится. Игроки из локальной сети смогут подключаться по адресу хоста. Белый список сохранится.', 'Открыть')) return;
      options.ip = null;
    }
    if (['stop','restart'].includes(action) &&
      !await ask(action === 'stop' ? 'Остановить сервер?' : 'Перезапустить сервер?', 'Игроки отключатся. Мир сохранится перед остановкой.', action === 'stop' ? 'Остановить' : 'Перезапустить', true)) return;
    clearTicket();
    const result = await remote(action,options);
    if (action === 'backup') {
      await listBackups();
      return 'Копия создана и проверена.';
    }
    await refresh();
    return result.preflight?.warnings?.join('\n') || result.warnings?.join('\n');
  });
}
async function listBackups() {
  $('backups').replaceChildren();
  const backups = await remote('backups');
  if (!backups.length) {
    const empty = el('p','','hint');
    setText(empty, 'Копий пока нет.');
    $('backups').append(empty);
  }
  const locale = uiLocale();
  for (const b of [...backups].reverse()) {
    const backup_id = b.backup_id;
    $('backups').append(row(
      new Date(b.created_unix * 1000).toLocaleString(locale), b.files + ' ' + t('файлов') + ' · ' + backup_id,
      button(t('Проверить'), () => run('Проверяем копию…', async () => {
        await remote('verify',{backup_id});
        return 'Контрольные суммы совпадают.';
      })),
      button(t('Восстановить'), () => run('Восстанавливаем мир…', async () => {
        if (!await ask('Восстановить мир?', 'Текущие файлы останутся в отдельной папке. Вместо них будет загружена эта копия.', 'Восстановить', true)) return;
        await remote('restore',{backup_id,confirm:true});
        await refresh();
        return 'Мир восстановлен.';
      }),!stopped())
    ));
  }
}
let showInstalled = false, pluginSearchTimer, searchEpoch = 0, pluginOffset = 0;
let installedPlugins = [], results = [];
const picked = new Map();
const pluginMetaCache = new Map();
const pluginMetaInFlight = new Set();
const catalogName = source => source === 'curseforge' ? 'CurseForge' : 'Modrinth';
const pluginId = item => item.project_id || item.slug;
const pluginWorld = () => status && ['paper','purpur'].includes(status.server.engine);
const safePluginIcon = raw => (typeof raw === 'string' && /^https:\/\/(?:cdn\.modrinth\.com|media\.forgecdn\.net)\//.test(raw)) ? raw : 'assets/logo.png';
const cleanManualName = file => String(file || '').replace(/\.jar(?:\.disabled)?$/i, '');
const rememberPluginMeta = item => {
  const id = pluginId(item);
  if (!id) return;
  pluginMetaCache.set(id, {
    icon_url: safePluginIcon(item.icon_url),
    description: item.description || '',
    author: item.author || '',
    title: item.title || '',
  });
};
function applyServerPluginMeta(card, item) {
  const meta = pluginMetaCache.get(item.project_id);
  if (!meta) return;
  const img = card.querySelector('.mod-icon');
  if (img && meta.icon_url) img.src = safePluginIcon(meta.icon_url);
  const author = card.querySelector('.mod-author');
  if (author && meta.author) {
    author.replaceChildren();
    const lbl = document.createElement('span');
    setText(lbl, 'автор: ');
    const val = document.createElement('span');
    val.textContent = meta.author;
    author.append(lbl, val);
    author.hidden = false;
  }
  const desc = card.querySelector('.mod-desc');
  if (desc && meta.description) {
    const extras = [];
    if (item.integrity === 'changed') extras.push(t('Файл изменён'));
    if (item.dependencies?.length) extras.push(t('Зависимости —') + ' ' + item.dependencies.join(', '));
    desc.textContent = extras.length ? `${meta.description} · ${extras.join(' · ')}` : meta.description;
  }
}
async function enrichServerPlugins() {
  const missing = [...new Set(
    installedPlugins
      .filter(item => item.managed && item.source !== 'curseforge' && item.project_id && !pluginMetaCache.has(item.project_id) && !pluginMetaInFlight.has(item.project_id))
      .map(item => item.project_id)
  )];
  if (!missing.length) return;
  missing.forEach(id => pluginMetaInFlight.add(id));
  try {
    for (let i = 0; i < missing.length; i += 50) {
      const chunk = missing.slice(i, i + 50);
      const resp = await fetch(`https://api.modrinth.com/v2/projects?ids=${encodeURIComponent(JSON.stringify(chunk))}`);
      if (!resp.ok) return;
      const list = await resp.json();
      for (const proj of (Array.isArray(list) ? list : [])) {
        if (!proj?.id) continue;
        pluginMetaCache.set(proj.id, {
          icon_url: safePluginIcon(proj.icon_url),
          description: proj.description || '',
          author: '',
          title: proj.title || '',
        });
      }
    }
    if (!showInstalled || tab !== 'plugins') return;
    for (const card of $('plugins').children) {
      const file = card.dataset?.file;
      const item = file && installedPlugins.find(p => p.file === file);
      if (item) applyServerPluginMeta(card, item);
    }
  } catch {
    // Keep cards readable offline with fallback icon and filename.
  } finally {
    missing.forEach(id => pluginMetaInFlight.delete(id));
  }
}
async function findPluginFileEntry(filename) {
  const server_id = status?.server?.server_id;
  if (!server_id) throw new Error(t('Не удалось определить ID сервера.'));
  let offset = 0;
  for (let pageIndex = 0; pageIndex < 20; pageIndex++) {
    const data = await remote('files', { op: 'list', server_id, path: 'plugins', offset });
    const match = (data.entries || []).find(entry => !entry.dir && entry.name === filename);
    if (match) return { server_id, entry: match };
    if (!data.has_more || !(data.entries || []).length) break;
    offset += data.entries.length;
  }
  throw new Error(t('Файл плагина не найден в каталоге plugins. Обнови список.'));
}
function manualPluginToggle(item) {
  if (!pluginWorld() || !stopped() || busy) return Promise.resolve();
  cancelSearch();
  const enable = !item.enabled;
  const targetName = enable ? item.file.replace(/\.disabled$/i, '') : item.file + '.disabled';
  if (!targetName || targetName === item.file) return Promise.resolve();
  return run(enable ? 'Включаем плагин…' : 'Отключаем плагин…', async () => {
    try {
      const { server_id, entry } = await findPluginFileEntry(item.file);
      await remote('files', {
        op: 'rename',
        server_id,
        path: 'plugins/' + item.file,
        destination: 'plugins/' + targetName,
        revision: entry.revision,
      });
      installedPlugins = await remote('plugins');
      drawPlugins();
      return enable ? 'Плагин включён.' : 'Плагин отключён.';
    } catch (e) {
      if (status && tab === 'plugins') {
        installedPlugins = await remote('plugins').catch(() => installedPlugins);
        drawPlugins();
      }
      throw e;
    }
  });
}
function managedPluginDelete(item) {
  if (!pluginWorld() || !stopped() || busy) return Promise.resolve();
  cancelSearch();
  const project = pluginId(item);
  if (!project) return Promise.resolve();
  return run('', async () => {
    const safeName = String(item.title || item.slug || item.file).replaceAll('&', '&amp;').replaceAll('<', '&lt;');
    if (!await ask('Удалить плагин?',
      '<strong data-i18n-ignore>' + safeName + '</strong><br><br>' + t('Файл будет удалён с сервера без возможности отмены.'),
      'Удалить', true)) return;
    notice('Удаляем плагин…', 'busy');
    try {
      await remote('plugin-delete', { project });
      installedPlugins = await remote('plugins');
      drawPlugins();
      return 'Плагин удалён.';
    } catch (e) {
      const msg = String(e);
      if (/unknown variant|plugin-delete|недоступна|неизвестн/i.test(msg)) {
        throw new Error(t('Для удаления плагина из каталога обнови ChillServer на хосте (нажми «Сменить хост» → «Установить на хост») или отключи его переключателем.'));
      }
      if (status && tab === 'plugins') {
        installedPlugins = await remote('plugins').catch(() => installedPlugins);
        drawPlugins();
      }
      throw e;
    }
  });
}
function manualPluginDelete(item) {
  if (!pluginWorld() || !stopped() || busy) return Promise.resolve();
  cancelSearch();
  return run('', async () => {
    const safeName = item.file.replaceAll('&', '&amp;').replaceAll('<', '&lt;');
    if (!await ask('Удалить плагин?',
      '<strong data-i18n-ignore>' + safeName + '</strong><br><br>' + t('Файл будет удалён с сервера без возможности отмены.'),
      'Удалить', true)) return;
    notice('Удаляем плагин…', 'busy');
    try {
      const { server_id, entry } = await findPluginFileEntry(item.file);
      await remote('files', {
        op: 'delete',
        server_id,
        path: 'plugins/' + item.file,
        revision: entry.revision,
        confirm: true,
      });
      installedPlugins = await remote('plugins');
      drawPlugins();
      return 'Плагин удалён.';
    } catch (e) {
      if (status && tab === 'plugins') {
        installedPlugins = await remote('plugins').catch(() => installedPlugins);
        drawPlugins();
      }
      throw e;
    }
  });
}
function cancelSearch() {
  clearTimeout(pluginSearchTimer);
  searchEpoch++;
}
function resetPlugins() {
  cancelSearch();
  showInstalled = false;
  installedPlugins = [];
  results = [];
  picked.clear();
  $('query').value = '';
}
function syncBatch() {
  $('batch').hidden = !picked.size || showInstalled || !stopped() || !pluginWorld();
  setText($('install-plugins'), 'Установить (' + picked.size + ')');
  $('install-plugins').title = [...picked.values()].map(item => item.title).join(', ');
}
function pluginHeader() {
  const valid = pluginWorld();
  const provider = catalogName($('source').value);
  $('plugin-toolbar').hidden = !valid;
  $('search').hidden = showInstalled || !valid;
  setText($('catalog'), 'Каталог ' + provider);
  $('catalog').classList.toggle('active', !showInstalled);
  $('installed').classList.toggle('active', showInstalled);
  $('plugin-count').textContent = installedPlugins.filter(i => i.enabled).length;
  $('query').placeholder = t('Поиск плагинов на ' + provider + ' (WorldEdit, LuckPerms, Chunky)…');
  $('plugin-context').textContent = engines[status.server.engine] + ' ' + status.server.version;
  const note = !valid ? 'Vanilla не поддерживает плагины. Для плагинов создай сервер на Paper или Purpur.'
    : needsUpdate() ? 'Обнови ChillServer, чтобы открыть оба каталога.'
    : !stopped() ? 'Останови сервер на вкладке «Обзор», чтобы изменить плагины.' : '';
  setText($('plugin-note'), note);
  $('plugin-note').hidden = !note;
  $('more').hidden = true;
  syncBatch();
}
function pluginCard(item) {
  rememberPluginMeta(item);
  const project = pluginId(item);
  const installedMatch = installedPlugins.find(i => i.enabled && (i.project_id === project || (i.slug && i.slug === item.slug)));
  const installed = !!installedMatch;
  const canDisableManaged = !!(installedMatch && installedMatch.managed && stopped());
  const card = el('div','','mod-card' + (installed ? ' installed' : ''));
  const icon = document.createElement('img');
  icon.className = 'mod-icon';
  icon.loading = 'lazy';
  icon.alt = '';
  icon.referrerPolicy = 'no-referrer';
  icon.onerror = () => { icon.onerror = null; icon.src = 'assets/logo.png'; };
  icon.src = safePluginIcon(item.icon_url);
  const heading = el('div','','mod-header-info');
  const title = el('div',item.title || item.slug,'mod-title');
  title.title = title.textContent;
  heading.setAttribute('data-i18n-ignore','');
  heading.append(title,el('div',t('автор ·') + ' ' + (item.author || t('не указан')),'mod-author'));
  const desc = el('p',item.description,'mod-desc');
  desc.setAttribute('data-i18n-ignore','');
  const stats = el('div','','mod-stats');
  const count = Intl.NumberFormat(uiLocale(),{notation:'compact',maximumFractionDigits:1}).format(item.downloads || 0);
  const srcBadge = el('span',catalogName(item.source),'mod-source-badge');
  srcBadge.dataset.source = item.source === 'curseforge' ? 'curseforge' : 'modrinth';
  stats.append(el('span',count,'mod-stat-downloads'), srcBadge);
  const actions = el('div','','cs-plugin-actions');
  const canInstall = stopped() && !installed && item.available !== false && !!project;
  if (canInstall) {
    const pick = document.createElement('input');
    pick.type = 'checkbox';
    pick.checked = picked.has(project);
    pick.setAttribute('aria-label',t('Выбрать') + ' ' + title.textContent);
    pick.onchange = () => {
      if (pick.checked) picked.set(project,item); else picked.delete(project);
      syncBatch();
    };
    actions.append(pick);
  }
  const install = el('button','','btn-install-mod' + (installed ? ' is-installed' : ''));
  install.type = 'button';
  if (installed) {
    const okSpan = el('span','','btn-label-installed');
    setText(okSpan, '✓ Установлен');
    if (canDisableManaged) {
      const rmSpan = el('span','','btn-label-remove');
      setText(rmSpan, 'Отключить');
      install.replaceChildren(okSpan, rmSpan);
      install.title = t('Отключить плагин');
      install.onclick = () => pluginAction([installedMatch], false);
    } else {
      install.replaceChildren(okSpan);
      install.disabled = true;
    }
  } else {
    setText(install, item.available === false ? 'Недоступен' : 'Установить');
    install.disabled = !canInstall;
    if (item.available === false) install.title = t('Автор запретил загрузку вне CurseForge.');
    install.onclick = () => pluginAction([item],true);
  }
  actions.append(install);
  card.append(icon,heading,desc,stats,actions);
  return card;
}
function installedPluginCard(item) {
  const meta = item.project_id ? pluginMetaCache.get(item.project_id) : null;
  const card = el('div','','mod-card installed-mod-card' + (item.enabled ? '' : ' disabled'));
  card.dataset.file = item.file;
  const icon = document.createElement('img');
  icon.className = 'mod-icon';
  icon.loading = 'lazy';
  icon.alt = '';
  icon.referrerPolicy = 'no-referrer';
  icon.onerror = () => { icon.onerror = null; icon.src = 'assets/logo.png'; };
  icon.src = safePluginIcon(meta?.icon_url);

  const heading = el('div','','mod-header-info');
  heading.setAttribute('data-i18n-ignore','');
  const displayName = item.managed ? (item.title || item.slug || item.file) : cleanManualName(item.file);
  const title = el('div', displayName, 'mod-title');
  title.title = item.file;
  heading.append(title);

  const author = el('div','','mod-author');
  if (meta?.author) {
    const lbl = document.createElement('span');
    setText(lbl, 'автор: ');
    const val = document.createElement('span');
    val.textContent = meta.author;
    author.append(lbl, val);
  } else {
    author.hidden = true;
  }
  heading.append(author);
  if (item.version) heading.append(el('span', item.version, 'mod-loader-tag'));

  const extras = [];
  if (item.integrity === 'changed') extras.push(t('Файл изменён'));
  if (item.dependencies?.length) extras.push(t('Зависимости —') + ' ' + item.dependencies.join(', '));
  const baseDesc = meta?.description || item.file;
  const desc = el('p', extras.length ? `${baseDesc} · ${extras.join(' · ')}` : baseDesc, 'mod-desc');
  desc.setAttribute('data-i18n-ignore','');

  const stats = el('div','','mod-stats');
  const srcKey = item.managed ? (item.source === 'curseforge' ? 'curseforge' : 'modrinth') : 'local';
  const srcBadge = el('span', item.managed ? catalogName(item.source) : t('Локально'), 'mod-source-badge');
  srcBadge.dataset.source = srcKey;
  if (!item.managed) srcBadge.removeAttribute('data-i18n-ignore');
  const stateSpan = el('span', '');
  setText(stateSpan, item.enabled ? 'Включён' : 'Отключён');
  stats.append(srcBadge, stateSpan);
  if (!item.managed) {
    const manualSpan = el('span', '');
    setText(manualSpan, 'Добавлен вручную');
    stats.append(manualSpan);
  }

  const actions = el('div','','installed-mod-actions');
  const switchLabel = document.createElement('label');
  switchLabel.className = 'switch';
  switchLabel.title = t(item.enabled ? 'Отключить плагин' : 'Включить плагин');
  const toggle = document.createElement('input');
  toggle.type = 'checkbox';
  toggle.className = 'mod-toggle-input';
  toggle.checked = !!item.enabled;
  toggle.disabled = !stopped();
  const slider = el('span','','slider-round');
  switchLabel.append(toggle, slider);
  toggle.onchange = () => {
    const work = item.managed ? pluginAction([item], !item.enabled) : manualPluginToggle(item);
    if (work && work.finally) {
      work.finally(() => {
        if (toggle.isConnected) toggle.checked = !!item.enabled;
      });
    } else {
      toggle.checked = !!item.enabled;
    }
  };
  actions.append(switchLabel);

  const delBtn = el('button','','btn-delete-mod');
  delBtn.type = 'button';
  delBtn.disabled = !stopped();
  setText(delBtn, 'Удалить');
  delBtn.title = t('Удалить плагин');
  delBtn.onclick = () => item.managed ? managedPluginDelete(item) : manualPluginDelete(item);
  actions.append(delBtn);

  card.append(icon, heading, desc, stats, actions);
  return card;
}
function drawPlugins() {
  pluginHeader();
  const grid = $('plugins');
  grid.replaceChildren();
  if (!pluginWorld() || needsUpdate()) return;
  if (showInstalled) {
    if (!installedPlugins.length) {
      const empty = el('p','','hint');
      setText(empty, 'На этом сервере нет плагинов.');
      grid.append(empty);
      return;
    }
    grid.append(...installedPlugins.map(installedPluginCard));
    riseIn([...grid.children].slice(0, 12), { step: 28, distance: 8 });
    enrichServerPlugins();
    return;
  }
  if (!results.length) {
    const empty = el('p','','hint');
    setText(empty, 'Совместимых плагинов не найдено.');
    grid.append(empty);
  } else grid.append(...results.map(pluginCard));
  $('more').hidden = pluginOffset === 0;
}
async function loadCatalog(more = false) {
  cancelSearch();
  if (tab !== 'plugins' || !visible() || !pluginWorld() || needsUpdate() || showInstalled) return;
  const epoch = searchEpoch;
  const source = $('source').value;
  const query = $('query').value.trim();
  const offset = more ? pluginOffset : 0;
  if (!more) {
    pluginHeader();
    const loading = el('p','','hint');
    setText(loading, 'Загружаем плагины…');
    $('plugins').replaceChildren(loading);
  }
  $('more').disabled = true;
  try {
    const batch = await remote('plugin-search',{query,source,offset});
    if (epoch !== searchEpoch) return;
    const existing = new Set(more ? results.map(pluginId) : []);
    const items = batch.filter(item => !existing.has(pluginId(item)));
    results = more ? results.concat(items) : items;
    pluginOffset = batch.length === 20 && items.length && offset < 9960 ? offset + 20 : 0;
    drawPlugins();
    riseIn([...$('plugins').children].slice(offset, offset+8),{step:30,distance:8});
  } catch (e) {
    if (epoch === searchEpoch) {
      if (!more) $('plugins').replaceChildren(el('p',String(e),'hint'));
      else notice(String(e),'error');
    }
  } finally { if (epoch === searchEpoch) $('more').disabled = false; }
}
async function listPlugins() {
  pluginHeader();
  $('plugins').replaceChildren();
  if (!pluginWorld() || needsUpdate()) return;
  installedPlugins = await remote('plugins');
  if (showInstalled) drawPlugins();
  else loadCatalog();
}
function pluginAction(items, install) {
  if (!pluginWorld() || !stopped() || !items.length || busy) return;
  cancelSearch();
  const reenable = install && items.length === 1 && items[0].managed && items[0].enabled === false;
  return run('', async () => {
    const names = items.map(i => i.title || i.slug || pluginId(i)).join(', ').replaceAll('&','&amp;').replaceAll('<','&lt;');
    if (!await ask(reenable ? 'Включить плагин?' : install ? 'Установить плагины?' : 'Отключить плагин?',
      '<strong data-i18n-ignore>' + names + '</strong><br><br>' + t(install
        ? 'Плагины выполняются на сервере. Устанавливай их только от авторов, которым доверяешь.'
        : 'Файл сохранится на сервере. Плагин можно будет включить снова.'),
      reenable ? 'Включить' : install ? 'Установить' : 'Отключить')) return;
    const notes = [];
    let done = 0;
    for (const item of items) {
      const project = pluginId(item);
      notice(t(reenable ? 'Включаем' : install ? 'Устанавливаем' : 'Отключаем') + ' ' + (item.title || item.slug) + ' · ' + (done+1) + ' / ' + items.length,'busy');
      try {
        const r = await remote(install ? 'plugin-install' : 'plugin-remove', install ? {project,trust:true} : {project});
        picked.delete(project);
        done++;
        notes.push(...(r.warnings || []));
      } catch (e) {
        if (!status || tab !== 'plugins') throw e;
        installedPlugins = await remote('plugins');
        drawPlugins();
        throw new Error((done ? t('Установлено плагинов') + ' · ' + done + ' / ' + items.length + '. ' : '') + String(e));
      }
    }
    installedPlugins = await remote('plugins');
    drawPlugins();
    return [reenable ? t('Плагин включён.') : install ? t('Установлено плагинов') + ' · ' + done : t('Плагин отключён.'), ...notes].join(' ');
  });
}

function schedulePoll() {
  clearTimeout(pollTimer);
  if (!visible() || busy || polling || !status || creating || lostConnection) return;
  if (tab === 'console' && !paused) pollTimer = setTimeout(poll,2300);
  else if (tab === 'overview' && ['starting','stopping'].includes(status.process.state)) pollTimer = setTimeout(poll,3000);
}
async function poll() {
  if (!visible() || busy || polling || !status || creating) return;
  polling = true;
  const epoch = generation, selected = name, view = tab;
  const stale = () => epoch !== generation || name !== selected || tab !== view || busy;
  try {
    if (tab === 'console') {
      const result = await remote('tail',{cursor,lines:80});
      if (stale() || paused) return;
      cursor = result.cursor;
      if (result.state) status.process.state = result.state;
      paintStatus();
      const log = $('output');
      if (result.lines?.length) {
        log.textContent = (log.textContent + result.lines.join('\n') + '\n').slice(-196608);
        if ($('follow').checked) log.scrollTop = log.scrollHeight;
      }
    } else if (tab === 'overview') {
      const result = await remote('status');
      if (stale()) return;
      status = result;
      paintStatus();
    }
  } catch (e) {
    if (!stale()) {
      paused = true;
      lostConnection = true;
      setText($('pause'), 'Продолжить');
      notice(String(e),'error');
      if (tab === 'overview') return;
    }
  } finally {
    polling = false;
    schedulePoll();
  }
}
function togglePause(value) {
  paused = value;
  setText($('pause'), paused ? 'Продолжить' : 'Пауза');
  if (!paused) { lostConnection = false; notice(); poll(); }
  else clearTimeout(pollTimer);
}
function openFiles() {
  if (needsUpdate()) return files.unavailable(status.path);
  return run('Открываем каталог…', async () => {
    await refresh();
    await files.open({host, name, serverId:status.server.server_id, root:status.path, stopped:stopped()});
  });
}
function pickTab(next) {
  if (busy) return;
  notice();
  lostConnection = false;
  if (next === 'config') return openSettings(false);
  showPane(next);
  if (next === 'console') togglePause(false);
  if (next === 'files') openFiles();
  if (next === 'backups') run('Загружаем копии…',listBackups);
  if (next === 'plugins') run('Получаем список плагинов…', listPlugins);
  if (next === 'overview') run('Запрашиваем состояние…', refresh);
}
function copy(id) {
  const source = $(id);
  if (!navigator.clipboard) { notice('Выдели и скопируй текст вручную.', 'error'); return; }
  navigator.clipboard.writeText(source.value || source.textContent)
    .then(() => notice('Скопировано.'))
    .catch(() => notice('Выдели и скопируй текст вручную.', 'error'));
}
export function initChillServer() {
  files = createFileBrowser({$,el,button,copy,run,remote,invoke});
  for (const select of page.querySelectorAll('select')) setupCustomSelect(select);
  function close() {
    if ($('file-dialog').open) return;
    page.querySelectorAll('.custom-select-menu').forEach(menu => menu.dismissSelect?.());
    page.classList.add('hidden');
    if ($('setup').open) $('setup').close('cancel');
    clearTimeout(pollTimer);
    cancelSearch();
    clearTicket();
    $('password').value = '';
    if (!host || !$('welcome').hidden) { resetSession(); return; }
    awayUntil = Date.now() + grace;
    invoke('chill_visibility',{visible:false}).catch(() => {});
    clearTimeout(awayTimer);
    awayTimer = setTimeout(() => { if (!visible()) resetSession(); }, grace);
  }
  document.getElementById('btn-chill').addEventListener('click', () => {
    if (visible()) return;
    clearTimeout(awayTimer);
    if (awayUntil && Date.now() >= awayUntil) resetSession();
    awayUntil = 0;
    page.classList.remove('hidden');
    if ($('welcome').hidden) {
      const epoch = generation;
      invoke('chill_visibility',{visible:true}).then(ok => {
        if (epoch !== generation || !visible()) return;
        if (!ok) { resetSession(); renderSaved(); return; }
        if (tab === 'overview' || tab === 'console') poll();
        if (tab === 'plugins' && !showInstalled) loadCatalog();
      }).catch(() => { if (epoch === generation) resetSession(); });
      return;
    }
    renderSaved();
    animate($('add'));
    animate(page.querySelector('.cs-start'));
  });
  $('close').addEventListener('click', close);
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && !$('setup').open && visible() && document.getElementById('modal-confirm').classList.contains('hidden')) close();
  });
  $('deb').onclick = () => run('Выбери папку для установщика…', async () => {
    const path = await invoke('chill_package');
    if (path) return t('Пакет сохранён в') + ' ' + path + '. ' + t('Перенеси его на хост с Debian.');
  });
  $('by-password').onclick = () => authMode(true);
  $('by-key').onclick = () => authMode(false);
  $('host').oninput = () => { $('password').value = ''; notice(); };
  $('skip').onclick = () => $('setup').close('cancel');
  $('deploy').onclick = () => { if ($('add').reportValidity()) connect($('host').value,true); };
  $('upgrade-host').onclick = () => run('',async () => await upgrade() ? 'ChillServer обновлён.' : '');
  $('notice').onclick = () => notice();
  $('add').onsubmit = e => { e.preventDefault(); connect($('host').value); };
  $('switch').onclick = () => { resetSession(); renderSaved(); };
  $('world').onchange = () => run('Открываем мир…', () => selectWorld($('world').value));
  $('refresh').onclick = () => tab === 'files' && !needsUpdate() ? openFiles()
    : run('Обновляем список миров…', async () => populate(await remote('list',{},''),name));
  $('new').onclick = () => { notice(); openSettings(true); };
  $('cancel').onclick = () => { notice(); cancelEdit(); };
  $('engine').onchange = () => {
    $('heap').value = $('engine').value === 'vanilla' ? 2048 : 1536;
    describeSettings();
    versions();
  };
  $('settings').onsubmit = e => { e.preventDefault(); saveSettings(true); };
  $('create-only').onclick = () => { if ($('settings').reportValidity()) saveSettings(false); };
  $('configure').onclick = () => {
    pickTab('config');
    $('access').focus({preventScroll:true});
    $('access').scrollIntoView({block:'start'});
  };
  $('restrict').onchange = $('network').onchange = () => {
    describeSettings();
    riseIn([$('net-note'), $('restrict-note'), $('allowed')],{step:25,distance:6});
  };
  $('read-eula').onclick = () => run('',async () => { await invoke('chill_eula'); });
  $('copy-ticket').onclick = () => copy('ticket');
  $('copy-address').onclick = () => copy('address');
  for (const b of page.querySelectorAll('[data-tab]')) b.onclick = () => pickTab(b.dataset.tab);
  for (const b of page.querySelectorAll('[data-act]')) b.onclick = () => perform(b.dataset.act);
  $('pause').onclick = () => togglePause(!paused);
  $('send').onsubmit = e => {
    e.preventDefault();
    const command = $('command').value.trim();
    if (!command || busy) return;
    run('Отправляем команду…',async () => {
      await remote('term',{command});
      $('command').value = '';
    }).then(() => { if (!paused && visible() && tab === 'console') poll(); });
  };
  $('source').value = localStorage.getItem('content_provider') === 'curseforge' ? 'curseforge' : 'modrinth';
  $('source').onchange = () => loadCatalog();
  $('search').onsubmit = e => { e.preventDefault(); loadCatalog(); };
  $('query').oninput = () => {
    cancelSearch();
    pluginSearchTimer = setTimeout(() => loadCatalog(),380);
  };
  $('catalog').onclick = () => { showInstalled = false; loadCatalog(); };
  $('installed').onclick = () => { cancelSearch(); showInstalled = true; drawPlugins(); };
  $('more').onclick = () => loadCatalog(true);
  $('install-plugins').onclick = () => pluginAction([...picked.values()], true);
  $('clear-plugins').onclick = () => { picked.clear(); drawPlugins(); };
}
