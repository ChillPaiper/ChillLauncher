import test from 'node:test';
import assert from 'node:assert/strict';
import { english } from './locale-messages.js';
import { translateMessage as tr, normalizeLanguage } from './locale-translate.js';

test('language normalization keeps Russian as the existing default', () => {
  assert.equal(normalizeLanguage(null), 'ru');
  assert.equal(normalizeLanguage('de'), 'ru');
  assert.equal(normalizeLanguage('en'), 'en');
  assert.equal(tr('Настройки', 'ru'), 'Настройки');
  assert.equal(tr('Настройки', 'en'), 'Settings');
});

test('dynamic room ports, versions and counts are preserved', () => {
  assert.equal(tr('Порт Minecraft у хозяина: 25565', 'en'), "Host's Minecraft port: 25565");
  assert.equal(tr('Участников: 14', 'en'), 'Players: 14');
  assert.equal(tr('Minecraft 1.21.1 запущен!', 'en'), 'Minecraft 1.21.1 launched!');
  assert.equal(tr('Файлы 0/135', 'en'), 'Files 0/135');
  assert.equal(tr('  1.5 МБ\n', 'en'), '  1.5 MB\n');
});

test('project titles, nicknames and paths are opaque placeholder values', () => {
  assert.equal(tr('Вошёл как Настройки (Offline)', 'en'), 'Signed in as Настройки (Offline)');
  assert.equal(tr('Мод «Моды» успешно установлен!', 'en'), 'Mod “Моды” installed successfully!');
  assert.equal(tr('Скин экспортирован в: C:\\Моды\\скин.png', 'en'), 'Skin exported to: C:\\Моды\\скин.png');
  assert.equal(tr('10.10.0.1:25565', 'en'), '10.10.0.1:25565');
});

test('nested owned diagnostics translate without changing technical details', () => {
  assert.equal(tr('Ошибка: Неверный файл темы', 'en'), 'Error: Invalid theme file');
  assert.equal(tr('Ошибка: HTTP 404: https://example.com/foo.jar', 'en'), 'Error: HTTP 404: https://example.com/foo.jar');
  assert.equal(tr('Моды • Версия: 1.7.10 • Загрузчик: Forge', 'en'), 'Mods • Version: 1.7.10 • Loader: Forge');
});

test('mod toggle notifications and deletion prompts translate their category labels', () => {
  assert.equal(tr('Мод «Моды» включен', 'en'), 'Mod “Моды” enabled');
  assert.equal(tr('Шейдер «Настройки» отключен', 'en'), 'Shader “Настройки” disabled');
  assert.equal(tr('Моды включены!', 'en'), 'Mods enabled!');
  assert.equal(tr('Текстур-паки отключены!', 'en'), 'Resource packs disabled!');
  assert.equal(tr('Вы действительно хотите удалить мод', 'en'), 'Are you sure you want to delete mod');
  assert.equal(tr('── Релизы ──', 'en'), '── Releases ──');
});

test('every translation preserves the complete set of placeholders', () => {
  const slots = value => [...value.matchAll(/\{\d+\}/g)].map(match => match[0]).sort();
  for (const [source, target] of Object.entries(english)) {
    assert.deepEqual(slots(target), slots(source), source);
    assert.ok(target.length, source);
  }
});
