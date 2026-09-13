/**
 * ChillLauncher — Classic Design System
 * Enforces the signature classic neon magenta theme.
 */

export const CLASSIC_THEME = {
  id: 'chill-magenta',
  name: 'Chill Magenta (Classic)',
  color: '#d946ef',
  light: '#e879f9',
  dark: '#c026d3',
  glow: 'rgba(217, 70, 239, 0.35)',
  shadowGlow: '0 0 30px rgba(217, 70, 239, 0.25)',
  shadowGlowSm: '0 0 12px rgba(217, 70, 239, 0.2)',
  particleRgb: [217, 70, 239],
};

export function getActiveTheme() {
  return CLASSIC_THEME;
}

export function onThemeChange(cb) {
  if (typeof cb === 'function') {
    cb(CLASSIC_THEME);
  }
}

export function applyTheme() {
  const root = document.documentElement;
  root.style.setProperty('--color-primary', CLASSIC_THEME.color);
  root.style.setProperty('--color-primary-light', CLASSIC_THEME.light);
  root.style.setProperty('--color-primary-dark', CLASSIC_THEME.dark);
  root.style.setProperty('--color-primary-glow', CLASSIC_THEME.glow);
  root.style.setProperty('--shadow-glow', CLASSIC_THEME.shadowGlow);
  root.style.setProperty('--shadow-glow-sm', CLASSIC_THEME.shadowGlowSm);
  root.style.setProperty('--color-success', CLASSIC_THEME.light);
}

export function initThemes() {
  // Clear any legacy theme preference to ensure clean classic look
  localStorage.removeItem('chill_theme');
  applyTheme();
}
