/**
 * confirm.js — Custom In-App Confirmation Modal
 */

export function showConfirm({
  title = 'Подтверждение',
  message = 'Вы уверены?',
  confirmText = 'Подтвердить',
  cancelText = 'Отмена',
  danger = false,
} = {}) {
  return new Promise((resolve) => {
    const modal = document.getElementById('modal-confirm');
    const titleEl = document.getElementById('confirm-title');
    const messageEl = document.getElementById('confirm-message');
    const btnConfirm = document.getElementById('btn-confirm-ok');
    const btnCancel = document.getElementById('btn-confirm-cancel');
    const iconEl = document.getElementById('confirm-icon');

    if (!modal || !btnConfirm || !btnCancel) {
      resolve(window.confirm(message));
      return;
    }

    if (titleEl) titleEl.textContent = title;
    if (messageEl) messageEl.innerHTML = message;
    btnConfirm.textContent = confirmText;
    btnCancel.textContent = cancelText;

    if (danger) {
      btnConfirm.className = 'btn-modal-danger';
      if (iconEl) iconEl.className = 'confirm-icon is-danger';
    } else {
      btnConfirm.className = 'btn-modal-primary';
      if (iconEl) iconEl.className = 'confirm-icon';
    }

    const cleanup = (result) => {
      modal.classList.add('hidden');
      btnConfirm.removeEventListener('click', onConfirm);
      btnCancel.removeEventListener('click', onCancel);
      modal.removeEventListener('click', onOverlay);
      resolve(result);
    };

    const onConfirm = () => cleanup(true);
    const onCancel = () => cleanup(false);
    const onOverlay = (e) => {
      if (e.target === modal) cleanup(false);
    };

    btnConfirm.addEventListener('click', onConfirm);
    btnCancel.addEventListener('click', onCancel);
    modal.addEventListener('click', onOverlay);

    modal.classList.remove('hidden');
  });
}
