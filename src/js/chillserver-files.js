// Paths in the file IPC are relative to the selected world's data directory.
// The host's absolute path is shown for copying only.
import { t, setText, setAttr, getLanguage } from './i18n.js';
import { riseIn } from './motion.js';

const join = (dir, name) => dir ? dir + '/' + name : name;
const icons = {
  download:'M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4',
  rename:'M4 16 17 3l4 4L8 20H4v-4ZM14 6l4 4m-5 10h8',
  delete:'M4 6h16M9 6V3h6v3m-9 0 1 15h10l1-15m-8 4v7m4-7v7'
};
function icon(kind) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns,'svg');
  const path = document.createElementNS(ns,'path');
  svg.setAttribute('viewBox','0 0 24 24');
  svg.setAttribute('aria-hidden','true');
  path.setAttribute('d',icons[kind]);
  svg.append(path);
  return svg;
}
function size(bytes) {
  const lang = getLanguage();
  if (bytes < 1024) return bytes + (lang === 'ru' ? ' Б' : ' B');
  const unit = Math.min(4, Math.floor(Math.log(bytes) / Math.log(1024)));
  const units = lang === 'ru' ? ['Б','КиБ','МиБ','ГиБ','ТиБ'] : ['B','KiB','MiB','GiB','TiB'];
  const locale = lang === 'en' ? 'en-US' : lang === 'sr' ? 'sr-Latn-RS' : lang === 'sr-cyrl' ? 'sr-Cyrl-RS' : 'ru-RU';
  return (bytes / (1024 ** unit)).toLocaleString(locale,{maximumFractionDigits:1}) +
    ' ' + units[unit];
}
const formatDate = unix => {
  const lang = getLanguage();
  const locale = lang === 'en' ? 'en-US' : lang === 'sr' ? 'sr-Latn-RS' : lang === 'sr-cyrl' ? 'sr-Cyrl-RS' : 'ru-RU';
  return new Intl.DateTimeFormat(locale,{dateStyle:'short',timeStyle:'short'}).format(unix * 1000);
};
const titles = {mkdir:'Новая папка', create:'Новый файл', rename:'Переименовать', delete:'Удалить', save:'Редактор'};

export function createFileBrowser({$,el,button,copy,run,remote,invoke}) {
  const dialog = $('file-dialog'), form = $('file-form'), input = $('file-name'), editor = $('file-text');
  const list = $('file-list'), filter = $('file-filter'), crumbs = $('crumbs');
  let target = null, folder = '', entries = [], writable = false, skipped = 0, draft = null;
  const request = (op, path, extra = {}) => remote('files',{op,server_id:target.serverId,path,...extra});

  function clearDraft() {
    dialog.close();
    draft = null;
    input.value = editor.value = $('file-title').textContent = $('file-location').textContent = $('file-message').textContent = '';
  }
  function reset() {
    clearDraft();
    target = null;
    writable = false;
    entries = [];
    folder = filter.value = $('path').textContent = '';
    $('file-mode').textContent = $('file-note').textContent = '';
    $('file-tools').hidden = $('more-files').hidden = $('log-links').hidden = true;
    crumbs.replaceChildren();
    list.replaceChildren();
  }
  function unavailable(root) {
    reset();
    $('path').textContent = root;
    setText($('file-mode'), 'Для просмотра файлов обнови ChillServer кнопкой выше.');
  }
  async function open(next) {
    if (target?.serverId !== next.serverId || target?.host !== next.host) reset();
    target = next;
    breadcrumb();
    try { await load(folder); }
    catch (error) {
      if (target === next) {
        writable = false;
        entries = [];
        list.replaceChildren();
        $('file-tools').hidden = $('more-files').hidden = $('log-links').hidden = true;
        setText($('file-mode'), 'Не удалось прочитать папку. Нажми «Обновить», чтобы попробовать снова.');
        $('file-note').textContent = '';
      }
      throw error;
    }
  }

  const navigate = path => run('Открываем папку…', () => load(path));
  function breadcrumb() {
    $('path').textContent = folder ? join(target.root,folder) : target.root;
    const parts = folder ? folder.split('/') : [];
    crumbs.replaceChildren();
    [target.name,...parts].forEach((label,i) => {
      const path = parts.slice(0,i).join('/');
      if (i) crumbs.append(el('span','/'));
      const node = i === parts.length ? el('strong',label) : button(label,() => navigate(path),false,'btn-ghost');
      node.title = label;
      crumbs.append(node);
    });
  }
  function action(kind,label,fn) {
    const b = button('',fn,false,'btn-ghost cs-file-action cs-file-' + kind);
    b.title = label;
    b.setAttribute('aria-label',label);
    b.append(icon(kind));
    return b;
  }
  function fileRow(entry) {
    const path = join(folder,entry.name);
    const line = el('div','','cs-file-row');
    const open = button('', () => entry.dir ? navigate(path) : read(entry,path), false, 'cs-file-open');
    open.title = entry.name;
    open.append(el('bdi',entry.name));
    if (entry.dir) open.classList.add('is-dir');
    const actions = el('div','','cs-file-buttons');
    if (!entry.dir) {
      const dlLabel = t('Скачать') + ' ' + entry.name;
      const download = action('download',dlLabel,() => transfer(false,path));
      if (entry.size > 64 * 1024 * 1024) {
        download.disabled = true;
        setAttr(download, 'title', 'Можно скачать файл до 64 МиБ');
      }
      actions.append(download);
    }
    if (writable && entry.writable !== false) {
      actions.append(action('rename',t('Переименовать') + ' ' + entry.name,() => edit('rename',entry)),
        action('delete',t('Удалить') + ' ' + entry.name,() => edit('delete',entry)));
    }
    const sizeSpan = el('span','','hint cs-file-size');
    if (entry.dir) setText(sizeSpan, 'Папка');
    else sizeSpan.textContent = size(entry.size);
    const dateSpan = el('span',entry.modified ? formatDate(entry.modified) : '','hint cs-file-date');
    line.append(open,sizeSpan,dateSpan,actions);
    return line;
  }
  function filterRows() {
    const term = filter.value.trim().toLocaleLowerCase();
    let matches = 0;
    entries.forEach((entry,i) => {
      const match = !term || entry.name.toLocaleLowerCase().includes(term);
      list.children[i].hidden = !match;
      if (match) matches++;
    });
    const more = !$('more-files').hidden;
    const note = matches ? '' : term ? t('Совпадений нет.') : t('Папка пуста.');
    $('file-note').textContent = [note, more ? t('Загружена часть папки. Поиск работает по загруженным файлам.') : '',
      skipped ? t('Скрыты ссылки и служебные записи') + ' · ' + skipped : ''].filter(Boolean).join(' ');
  }
  async function load(path, more = false) {
    const data = await request('list',path,{offset:more ? entries.length : 0});
    if (path !== folder) {
      filter.value = '';
      $('scroll').scrollTop = 0;
    }
    folder = path;
    breadcrumb();
    writable = target.stopped && data.writable !== false;
    $('file-tools').hidden = !writable;
    $('log-links').hidden = false;
    setText($('file-mode'), writable ? 'Загрузка до 64 МиБ без перезаписи. Нажми на имя текстового файла, чтобы открыть редактор.'
      : 'Только чтение. Чтобы изменить файлы, останови сервер на вкладке «Обзор».');
    entries = more ? entries.concat(data.entries) : data.entries;
    skipped = data.skipped || 0;
    $('more-files').hidden = !data.has_more;
    if (more) list.append(...data.entries.map(fileRow));
    else {
      list.replaceChildren(...entries.map(fileRow));
      riseIn([$('file-mode'), crumbs],{step:35,distance:8});
    }
    filterRows();
  }

  function transfer(upload, path) {
    const current = target;
    return run(upload ? 'Выбери файл для загрузки…' : 'Выбери место для сохранения…', async () => {
      const {host,name,serverId} = current;
      const result = await invoke(upload ? 'chill_file_upload' : 'chill_file_download',{host,name,serverId,path});
      if (current !== target || !result) return;
      if (upload) {
        filter.value = '';
        await load(folder);
      }
      return t(upload ? 'Загружено' : 'Скачано') + ' · ' + result.name + ' · ' + size(result.bytes);
    });
  }
  function read(entry,path) {
    return run('Читаем файл…',async () => {
      const result = await request('read',path);
      if (!$('file-dialog').closest('.hidden')) edit('save',entry,result);
    });
  }

  function edit(op, entry = {}, data = {}) {
    const text = op === 'create' || op === 'save';
    const named = op !== 'save' && op !== 'delete';
    const readonly = !writable || entry.writable === false || data.truncated;
    const field = $('file-apply');
    const original = entry.name ? join(folder,entry.name) : folder;
    $('file-title').toggleAttribute('data-i18n-ignore',op === 'save');
    if (op === 'save') $('file-title').textContent = entry.name;
    else setText($('file-title'), op === 'delete' ? (entry.dir ? 'Удалить папку?' : 'Удалить файл?') : titles[op]);
    $('file-location').textContent = target.name + ' / ' + original;
    $('file-label').hidden = input.disabled = !named;
    input.value = entry.name || '';
    input.setCustomValidity('');
    editor.hidden = !text;
    editor.readOnly = !!readonly;
    editor.value = data.text || '';
    draft = {target, op, original, revision:data.revision ?? entry.revision ?? '',
      name:input.value, text:editor.value, crlf:data.text?.includes('\r\n')};
    form.inert = false;
    dialog.classList.toggle('is-editor',text);
    field.hidden = !!readonly;
    setText(field, op === 'delete' ? 'Удалить' : op === 'rename' ? 'Переименовать' : op === 'mkdir' ? 'Создать' : 'Сохранить');
    field.className = op === 'delete' ? 'btn-modal-danger' : 'btn btn-primary';
    setText($('file-close'), readonly ? 'Закрыть' : 'Отмена');
    $('file-message').textContent = '';
    setText($('file-hint'), op === 'delete' ? (entry.dir ? 'Удалить можно только пустую папку.' : 'Файл будет удалён с сервера без возможности отмены.')
      : data.truncated ? 'Показан конец файла. Полную версию можно скачать в каталоге.'
      : readonly ? 'Только чтение.'
      : original === 'server.properties' && op === 'save' ? 'При запуске настройки мира из ChillServer имеют приоритет.'
      : text ? 'Текст UTF-8 до 128 КиБ. Сохранить можно сочетанием Ctrl+S.' : '');
    discardPrompt(false);
    dialog.showModal();
    if (named) { input.focus(); input.select(); }
    else if (text) {
      editor.focus();
      editor.scrollTop = data.truncated || entry.name === 'latest.log' ? editor.scrollHeight : 0;
    } else $('file-close').focus();
  }
  function dirty() {
    return draft && (input.value !== draft.name || editor.value !== draft.text);
  }
  function discardPrompt(show) {
    $('file-unsaved').hidden = !show;
    $('file-actions').hidden = show;
    if (show) $('file-continue').focus();
  }
  function closeDialog() {
    if (form.inert) return;
    if (!dirty()) clearDraft();
    else discardPrompt($('file-unsaved').hidden);
  }
  function submit(e) {
    e.preventDefault();
    if (!draft || form.inert || $('file-apply').hidden || !$('file-unsaved').hidden) return;
    const {op,original,revision,target:current,crlf} = draft;
    if (target !== current || !writable) return;
    const name = input.value;
    if (!input.disabled && (!name.trim() || ['.','..','.chillserver'].includes(name) || /[\\/:\x00-\x1f]/.test(name)
      || new TextEncoder().encode(name).length > 255)) {
      input.setCustomValidity(t('Введи допустимое имя без пути, до 255 байт.'));
      input.reportValidity();
      return;
    }
    const destination = join(folder,name);
    const path = op === 'create' || op === 'mkdir' ? destination : original;
    const text = crlf ? editor.value.replace(/\n/g,'\r\n') : editor.value;
    const extra = op === 'delete' ? {revision,confirm:true} : op === 'rename' ? {revision,destination}
      : op === 'mkdir' ? {} : {revision,text};
    const message = $('file-message');
    if ((op === 'save' || op === 'create') && new TextEncoder().encode(text).length > 131072) {
      message.dataset.kind = 'error';
      message.textContent = t('Для редактора файл слишком большой. Ограничение 128 КиБ.');
      return;
    }
    run('',async () => {
      form.inert = true;
      message.dataset.kind = 'busy';
      message.textContent = t('Сохраняем изменения…');
      try {
        await request(op === 'create' ? 'save' : op,path,extra);
      } catch (error) {
        if (target === current) {
          form.inert = false;
          message.dataset.kind = 'error';
          message.textContent = String(error);
        }
        return;
      }
      clearDraft();
      if (op !== 'save' && op !== 'delete') filter.value = '';
      await load(folder);
      return op === 'delete' ? 'Удалено.' : 'Изменения сохранены.';
    });
  }

  $('copy-path').onclick = () => copy('path');
  $('open-logs').onclick = () => navigate('logs');
  $('latest').onclick = () => transfer(false,'logs/latest.log');
  $('more-files').onclick = () => run('Загружаем файлы…', () => load(folder,true));
  $('upload').onclick = () => transfer(true,folder);
  $('mkdir').onclick = () => edit('mkdir');
  $('touch').onclick = () => edit('create');
  filter.oninput = filterRows;
  input.oninput = () => input.setCustomValidity('');
  form.onsubmit = submit;
  form.oninput = () => discardPrompt(false);
  $('file-close').onclick = closeDialog;
  $('file-continue').onclick = () => { discardPrompt(false); (editor.hidden ? input : editor).focus(); };
  $('file-discard').onclick = clearDraft;
  dialog.oncancel = e => { e.preventDefault(); closeDialog(); };
  dialog.addEventListener('keydown',e => {
    if (e.key === 'Escape') e.stopPropagation();
    if ((e.ctrlKey || e.metaKey) && e.code === 'KeyS') {
      e.preventDefault();
      if (!editor.hidden && !editor.readOnly) form.requestSubmit();
    }
  });
  return {open, reset, unavailable};
}
