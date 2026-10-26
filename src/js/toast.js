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
  setText(el, message);
  
  container.appendChild(el);

  setTimeout(() => {
    el.style.transition = 'opacity 0.3s ease, translate 0.3s ease';
    el.style.opacity = '0';
    el.style.translate = '0 10px';
    setTimeout(() => {
      if (container.contains(el)) container.removeChild(el);
    }, 300);
  }, duration);
}
