import { english } from './locale-messages.js';

export const normalizeLanguage = value => value === 'en' ? 'en' : 'ru';
const quoteRegex = value => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const patterns = Object.entries(english).filter(([key]) => /\{\d+\}/.test(key)).map(([key, value]) => {
  const slots = [...key.matchAll(/\{(\d+)\}/g)].map(match => Number(match[1]));
  const source = key.split(/\{\d+\}/).map(quoteRegex).join('([\\s\\S]*?)');
  return { key, value, slots, regex: new RegExp('^' + source + '$'), weight: key.replace(/\{\d+\}/g, '').length };
}).sort((a, b) => b.weight - a.weight);

// Only these slots contain other launcher-owned labels. Names, paths, addresses,
// filenames and upstream project titles are opaque and are never translated.
const labelSlots = new Map([
  ['── {0} ──', [0]],
  ['{0} «{1}» удален', [0]], ['{0} «{1}» успешно установлен!', [0]],
  ['{0} «{1}» включен', [0]], ['{0} «{1}» отключен', [0]],
  ['{0} включены!', [0]], ['{0} отключены!', [0]],
  ['Вы действительно хотите удалить {0}', [0]],
  ['{0} нельзя установить для {1}. Выберите Fabric, Forge или NeoForge в поле «Тип» внизу.', [0]],
  ['{0} • Версия: {1} • Загрузчик: {2}', [0]],
  ['Включить {0}', [0]], ['Отключить {0}', [0]], ['Удалить {0}', [0]],
  ['Удаление: {0}', [0]], ['Открыть папку {0} в Проводнике', [0]],
  ['Тема «{0}» скачана и включена', [0]], ['[ChillLauncher] Возможная причина: {0}', [0]],
  ['Ошибка: {0}', [0]], ['Не удалось изменить тему: {0}', [0]],
  ['Не удалось выбрать источник загрузки: {0}', [0]],
  ['Ошибка установки: {0}', [0]], ['Ошибка загрузки: {0}', [0]],
  ['Не удалось создать комнату: {0}', [0]], ['Не удалось войти в комнату: {0}', [0]],
  ['Не удалось выйти из комнаты: {0}', [0]],
  ['{0}. Попроси хозяина открыть мир для сети и указать в комнате порт из чата Minecraft.', [0]],
]);

export function translateMessage(input, language = 'ru', depth = 0) {
  const text = String(input ?? '');
  if (normalizeLanguage(language) === 'ru' || text.length > 65536 || depth > 4) return text;
  const core = text.trim();
  let result = english[core];
  if (result === undefined) {
    for (const pattern of patterns) {
      const match = pattern.regex.exec(core);
      if (!match) continue;
      const values = Object.fromEntries(pattern.slots.map((slot, index) => [slot, match[index + 1]]));
      for (const slot of labelSlots.get(pattern.key) || []) {
        const raw = values[slot];
        let localized = translateMessage(raw, language, depth + 1);
        if (localized === raw && raw === raw.toLowerCase()) {
          const capitalized = raw.charAt(0).toUpperCase() + raw.slice(1);
          localized = translateMessage(capitalized, language, depth + 1);
          if (localized !== capitalized) localized = localized.toLowerCase();
          else localized = raw;
        }
        values[slot] = localized;
      }
      result = pattern.value.replace(/\{(\d+)\}/g, (_, slot) => values[slot] ?? '');
      break;
    }
  }
  if (result === undefined) return text;
  const start = text.indexOf(core);
  return text.slice(0, start) + result + text.slice(start + core.length);
}

export function hasTranslation(text) { return translateMessage(text, 'en') !== String(text ?? ''); }
