import { setText, localizeTree, t } from './i18n.js';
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
      resolve(window.confirm(t(message)));
      return;
    }

    if (titleEl) setText(titleEl, title);
    if (messageEl) {
      messageEl.replaceChildren();
      const template = document.createElement('template');
      template.innerHTML = String(message);
      const appendSafe = (source, target) => {
        source.childNodes.forEach(node => {
          if (node.nodeType === Node.TEXT_NODE) {
            target.appendChild(document.createTextNode(node.textContent || ''));
            return;
          }
          if (node.nodeType !== Node.ELEMENT_NODE) return;
          const tag = node.tagName.toLowerCase();
          if (tag === 'br') {
            target.appendChild(document.createElement('br'));
            return;
          }
          if (tag === 'b' || tag === 'strong') {
            const bold = document.createElement('strong');
            if (node.hasAttribute('data-i18n-ignore')) bold.setAttribute('data-i18n-ignore', '');
            appendSafe(node, bold);
            target.appendChild(bold);
            return;
          }
          appendSafe(node, target);
        });
      };
      appendSafe(template.content, messageEl);
      localizeTree(messageEl);
    }
    setText(btnConfirm, confirmText);
    setText(btnCancel, cancelText);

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
