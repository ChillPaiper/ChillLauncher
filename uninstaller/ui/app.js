const { invoke } = window.__TAURI__.core;
const byId = id => document.getElementById(id);
let busy = false, ready = false;
function screen(id) { for (const name of ['confirm','working','complete','error']) byId(name).classList.toggle('hidden', name !== id); }
function failed(error) { byId('error-message').textContent = String(error); screen('error'); }
async function close() { try { await invoke('win_close'); } catch (error) { failed(error); } }
for (const id of ['btn-close','cancel','finish','error-close']) byId(id).addEventListener('click', close);
byId('btn-minimize').addEventListener('click', () => invoke('win_minimize'));
byId('btn-maximize').addEventListener('click', () => invoke('win_maximize'));
byId('full').addEventListener('change', () => {
  byId('warning').classList.toggle('hidden', !byId('full').checked);
  document.querySelector('.mode-hint').classList.toggle('hidden', byId('full').checked);
});
async function plan(extraGameDir = null) {
  ready = false; byId('remove').disabled = true;
  try {
    const paths = await invoke('removal_plan', { extraGameDir });
    byId('paths').replaceChildren(...paths.map(path => { const li = document.createElement('li'); li.textContent = path; return li; }));
    byId('plan-error').classList.add('hidden'); ready = true;
  } catch (error) { byId('plan-error').textContent = String(error); byId('plan-error').classList.remove('hidden'); }
  byId('remove').disabled = !ready;
}
byId('add-folder').addEventListener('click', async () => {
  try { const folder = await invoke('pick_game_folder'); if (folder) await plan(folder); } catch (error) { failed(error); }
});
async function remove() {
  if (busy || !ready) return;
  const full = byId('full').checked; busy = true; screen('working'); byId('btn-close').disabled = true;
  try { await invoke('uninstall', { full });
    byId('result').textContent = full ? 'Лаунчер, игровые данные и настройки удалены.' : 'Лаунчер удалён. Игровые данные и настройки сохранены.';
    screen('complete');
  } catch (error) { failed(error); } finally { busy = false; byId('btn-close').disabled = false; }
}
byId('remove').addEventListener('click', remove); byId('retry').addEventListener('click', remove);
void plan();
