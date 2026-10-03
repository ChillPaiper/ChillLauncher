import { translateMessage, normalizeLanguage, hasTranslation } from './locale-translate.js';

const STORAGE_KEY = 'chill_language';
let language = normalizeLanguage(localStorage.getItem(STORAGE_KEY));
const bindings = new Map();
const attributes = ['title', 'placeholder', 'aria-label', 'alt', 'label'];
// User and third-party content must keep its original spelling in both languages.
const opaque = '[data-i18n-ignore], .account-item-name, .account-avatar img, .installed-item-name, .installed-version-name, .mod-author a';
let initialized = false;
let writes = 0;

export const getLanguage = () => language;
export const t = source => translateMessage(source, language);

function remember(node, field, source) {
  if (++writes % 500 === 0) prune();
  const entry = bindings.get(node) || new Map();
  if (hasTranslation(source)) {
    entry.set(field, String(source));
    bindings.set(node, entry);
  } else {
    entry.delete(field);
    if (!entry.size) bindings.delete(node);
  }
}

function prune() {
  for (const node of bindings.keys()) if (!node.isConnected) bindings.delete(node);
}

export function setText(element, value, localized = true) {
  const source = String(value ?? '');
  const ignored = !localized || element.matches?.(opaque) || element.closest?.('[data-i18n-ignore]');
  bindings.get(element)?.delete('textContent');
  element.textContent = ignored ? source : t(source);
  // Bind the text node, so later appended icons, author links and badges survive
  // a language change. Detached old nodes are pruned instead of being restored.
  const node = element.firstChild || element;
  remember(node, element.firstChild ? 'nodeValue' : 'textContent', ignored ? '' : source);
}

export function setAttr(element, name, value, localized = true) {
  const source = String(value ?? '');
  remember(element, name, localized ? source : '');
  element.setAttribute(name, localized ? t(source) : source);
}

// Translate known copy in markup without replacing the parent or its listeners.
// textContent assignments retain their source separately for immediate switching.
export function localizeTree(root) {
  const scope = root.content || root;
  const elements = scope.querySelectorAll ? [...scope.querySelectorAll('*')] : [];
  if (scope.nodeType === 1) elements.unshift(scope);
  for (const element of elements) {
    if (element.closest(opaque) || /^(SCRIPT|STYLE|TEXTAREA)$/.test(element.tagName)) continue;
    for (const attr of attributes) {
      if (!element.hasAttribute(attr)) continue;
      const source = bindings.get(element)?.get(attr);
      const current = element.getAttribute(attr);
      // A parent may refresh its children while its translated tooltip stays.
      // Keep the original Russian binding instead of treating English as data.
      if (source !== undefined && current === t(source)) continue;
      setAttr(element, attr, current);
    }
    for (const node of element.childNodes) {
      if (node.nodeType !== 3 || !hasTranslation(node.nodeValue)) continue;
      remember(node, 'nodeValue', node.nodeValue);
      node.nodeValue = t(node.nodeValue);
    }
  }
}

export function setHTML(element, source) {
  bindings.get(element)?.delete('textContent');
  element.innerHTML = source;
  localizeTree(element);
}

export function setLanguage(value) {
  language = normalizeLanguage(value);
  localStorage.setItem(STORAGE_KEY, language);
  document.documentElement.lang = language;
  prune();
  for (const [node, fields] of bindings) {
    for (const [field, source] of fields) {
      if (field === 'textContent' || field === 'nodeValue') node[field] = t(source);
      else node.setAttribute(field, t(source));
    }
  }
  const select = document.getElementById('language-select');
  if (select) select.value = language;
  window.dispatchEvent(new CustomEvent('language-changed', { detail: language }));
}

export function initI18n() {
  if (initialized) return;
  initialized = true;
  document.documentElement.lang = language;
  localizeTree(document.body);
  const select = document.getElementById('language-select');
  if (select) {
    select.value = language;
    select.addEventListener('change', () => setLanguage(select.value));
  }
}
