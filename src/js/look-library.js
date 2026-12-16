import { setText } from './i18n.js';
import { toast } from './toast.js';
import { showConfirm } from './confirm.js';

const { invoke } = window.__TAURI__.core;

export function initLibrary({ capture, apply, ready, uploading }) {
  const byId = id => document.getElementById(id);
  const library = byId('look-library');
  const column = library.closest('.settings-column');
  const list = byId('look-list');
  const field = byId('look-save-name');
  const cancel = byId('look-cancel');
  let renaming = null;
  let busy = false;

  function editName(theme) {
    renaming = theme;
    field.value = theme?.name || '';
    cancel.hidden = !theme;
    setText(byId('look-save-title'), theme ? 'Переименовать оформление' : 'Сохранить текущее оформление');
    if (theme) { field.focus(); field.select(); }
  }

  async function run(errorText, action) {
    if (busy || uploading()) return;
    busy = true;
    column.inert = true;
    library.setAttribute('aria-busy', 'true');
    try {
      await ready;
      await action();
    } catch (error) {
      console.warn('Theme operation failed', error);
      toast(['Такое название уже есть.', 'Введи название оформления.'].includes(error) ? error : errorText, 'error');
    } finally {
      library.removeAttribute('aria-busy');
      column.inert = false;
      busy = false;
    }
  }

  async function storeTheme(theme, replaceFiles) {
    await invoke('save_theme', {
      id: theme.id, name: theme.name, settings: replaceFiles ? capture() : null,
    });
    editName(null);
    await refresh();
    toast('Оформление сохранено.', 'success');
  }

  cancel.addEventListener('click', () => editName(null));
  byId('look-save').addEventListener('submit', event => {
    event.preventDefault();
    const theme = { id: renaming?.id || null, name: field.value };
    run('Не удалось сохранить оформление.', () => storeTheme(theme, !renaming));
  });

  function row(theme) {
    const item = document.createElement('div');
    item.className = 'setting look-item';
    const title = document.createElement('div');
    title.className = 'look-item-name';
    const colors = document.createElement('span');
    colors.className = 'look-dots';
    colors.setAttribute('aria-hidden', 'true');
    for (const color of theme.colors) {
      const dot = document.createElement('i');
      dot.style.backgroundColor = color;
      colors.append(dot);
    }
    const name = document.createElement('strong');
    name.setAttribute('data-i18n-ignore', '');
    name.textContent = theme.name;
    name.title = theme.name;
    title.append(colors, name);
    const actions = document.createElement('div');
    actions.className = 'look-actions';
    const button = (label, style, handler) => {
      const control = document.createElement('button');
      control.type = 'button';
      control.className = 'btn btn-sm ' + style;
      setText(control, label);
      control.addEventListener('click', handler);
      actions.append(control);
    };
    button('Применить', 'btn-secondary', () => run('Не удалось применить оформление.', async () => {
      await apply(await invoke('apply_theme', { id: theme.id }));
      toast('Оформление применено.', 'success');
    }));
    button('Переименовать', 'btn-ghost', () => editName(theme));
    button('Обновить', 'btn-ghost', () => run('Не удалось сохранить оформление.', async () => {
      if (await showConfirm({ title: 'Обновить оформление?', message: 'Текущие настройки заменят сохранённый вариант.', confirmText: 'Обновить' })) {
        await storeTheme(theme, true);
      }
    }));
    button('Удалить', 'btn-ghost btn-danger-text', () => run('Не удалось удалить оформление.', async () => {
      if (!await showConfirm({ title: 'Удалить оформление?', message: 'Сохранённый вариант будет удалён с этого компьютера.', confirmText: 'Удалить', danger: true })) return;
      await invoke('delete_theme', { id: theme.id });
      if (renaming?.id === theme.id) editName(null);
      await refresh();
    }));
    item.append(title, actions);
    return item;
  }

  async function refresh() {
    const all = await invoke('list_themes');
    list.replaceChildren(...all.map(row));
  }
  byId('btn-look').addEventListener('click', () => {
    editName(null);
    refresh().catch(() => toast('Не удалось открыть сохранённые оформления.', 'error'));
  });
}
