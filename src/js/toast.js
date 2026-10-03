import { setText } from './i18n.js';
/**
 * toast.js — Toast notification system
 */

export function toast(message, type = 'info', duration = 4000) {
  const container = document.getElementById('toast-container');
  if (!container) return;

  const el = document.createElement('div');
  el.className = `toast ${type}`;
  
  // Use textContent to prevent XSS (no innerHTML with user-controlled data)
  const iconSpan = document.createElement('span');
  const iconType = ['success', 'error', 'warning'].includes(type) ? type : 'info';
  iconSpan.className = `toast-icon toast-icon-${iconType}`;
  iconSpan.setAttribute('aria-hidden', 'true');
  const msgSpan = document.createElement('span');
  setText(msgSpan, message);
  el.appendChild(iconSpan);
  el.appendChild(msgSpan);
  
  container.appendChild(el);

  setTimeout(() => {
    el.style.opacity = '0';
    el.style.transform = 'translateY(10px)';
    el.style.transition = 'all 0.3s ease';
    setTimeout(() => {
      if (container.contains(el)) container.removeChild(el);
    }, 300);
  }, duration);
}
