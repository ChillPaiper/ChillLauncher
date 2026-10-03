import test from 'node:test';
import assert from 'node:assert/strict';

const storage = new Map();
globalThis.localStorage = { getItem: key => storage.get(key), setItem: (key, value) => storage.set(key, value) };
globalThis.CustomEvent = class { constructor(type, options) { this.type = type; this.detail = options.detail; } };
const events = [];
globalThis.window = { dispatchEvent: event => events.push(event) };
globalThis.document = { documentElement: { lang: 'ru' }, getElementById: () => null };
const { setText, setAttr, setLanguage, localizeTree } = await import('./i18n.js');
const element = () => ({ isConnected: true, textContent: '', matches: () => false, closest: () => null, attrs: new Map(), setAttribute(name, value) { this.attrs.set(name, value); } });

test('switching live text and tooltips is reversible and preserves user data', () => {
  const status = element(), name = element(), input = element();
  input.value = 'mc.example.org:25565';
  setText(status, 'Участников: 2');
  setAttr(input, 'placeholder', 'Код из 6 символов');
  setText(name, 'Настройки', false);
  setLanguage('en');
  assert.equal(status.textContent, 'Players: 2');
  assert.equal(input.attrs.get('placeholder'), '6-character code');
  assert.equal(input.value, 'mc.example.org:25565');
  assert.equal(name.textContent, 'Настройки');
  assert.equal(storage.get('chill_language'), 'en');
  assert.equal(document.documentElement.lang, 'en');
  setText(status, 'Участников: 14');
  assert.equal(status.textContent, 'Players: 14');
  setLanguage('ru');
  assert.equal(status.textContent, 'Участников: 14');
  assert.equal(input.attrs.get('placeholder'), 'Код из 6 символов');
  assert.equal(name.textContent, 'Настройки');
});

test('replaced or detached content is not resurrected when language changes', () => {
  const title = element();
  setText(title, 'Настройки');
  setText(title, 'User project', false);
  setLanguage('en');
  assert.equal(title.textContent, 'User project');
  const detached = element();
  setText(detached, 'Комнаты');
  detached.isConnected = false;
  setLanguage('ru');
  assert.equal(detached.textContent, 'Rooms');
});

test('switching a label keeps its appended author link and click handler', () => {
  const label = element();
  Object.defineProperty(label, 'textContent', {
    set(value) { this.firstChild = { nodeValue: value, isConnected: true }; },
    get() { return this.firstChild?.nodeValue || ''; },
  });
  const link = { textContent: 'Настройки', onclick: () => 'author' };
  setLanguage('ru');
  setText(label, 'автор: ');
  label.appendedLink = link;
  setLanguage('en');
  assert.equal(label.firstChild.nodeValue, 'by: ');
  assert.equal(label.appendedLink, link);
  assert.equal(link.onclick(), 'author');
  setLanguage('ru');
  assert.equal(label.firstChild.nodeValue, 'автор: ');
  assert.equal(link.textContent, 'Настройки');
});

test('refreshing translated children keeps the original tooltip binding', () => {
  const avatar = element();
  Object.assign(avatar, { nodeType: 1, tagName: 'DIV', childNodes: [], querySelectorAll: () => [], hasAttribute: key => avatar.attrs.has(key), getAttribute: key => avatar.attrs.get(key) });
  setLanguage('ru');
  setAttr(avatar, 'aria-label', 'Настроить скин');
  setLanguage('en');
  localizeTree(avatar);
  setLanguage('ru');
  assert.equal(avatar.attrs.get('aria-label'), 'Настроить скин');
});
