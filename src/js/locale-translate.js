import { english } from './locale-messages.js';
import { serbian } from './locale-messages-sr.js';
import { serbianCyrillic } from './locale-messages-sr-cyrl.js';

export const normalizeLanguage = value => value === 'en' ? 'en' : value === 'sr' ? 'sr' : value === 'sr-cyrl' ? 'sr-cyrl' : 'ru';
const quoteRegex = value => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const buildPatterns = dict => Object.entries(dict).filter(([key]) => /\{\d+\}/.test(key)).map(([key, value]) => {
  const slots = [...key.matchAll(/\{(\d+)\}/g)].map(match => Number(match[1]));
  const source = key.split(/\{\d+\}/).map(quoteRegex).join('([\\s\\S]*?)');
  return { key, value, slots, regex: new RegExp('^' + source + '$'), weight: key.replace(/\{\d+\}/g, '').length };
}).sort((a, b) => b.weight - a.weight);

const dictionaries = { en: english, sr: serbian, 'sr-cyrl': serbianCyrillic };
const patternsByLang = { en: buildPatterns(english), sr: buildPatterns(serbian), 'sr-cyrl': buildPatterns(serbianCyrillic) };

// Only these slots contain other launcher-owned labels. Names, paths, addresses,
// filenames and upstream project titles are opaque and are never translated.
const labelSlots = new Map([
  ['── {0} ──', [0]],
  ['{0} «{1}» удален', [0]], ['{0} «{1}» успешно установлен!', [0]],
  ['{0} «{1}» включен', [0]], ['{0} «{1}» отключен', [0]],
  ['{0} включены!', [0]], ['{0} отключены!', [0]],
  ['Вы действительно хотите удалить {0}', [0]],
  ['{0} нельзя установить для {1}. Выберите Fabric, Forge или NeoForge в поле «Тип» внизу.', [0]],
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
  const lang = normalizeLanguage(language);
  if (lang === 'ru' || text.length > 65536 || depth > 4) return text;
  const dict = dictionaries[lang];
  const patterns = patternsByLang[lang];
  const core = text.trim();
  let result = dict[core];
  if (result === undefined) {
    for (const pattern of patterns) {
      const match = pattern.regex.exec(core);
      if (!match) continue;
      const values = Object.fromEntries(pattern.slots.map((slot, index) => [slot, match[index + 1]]));
      for (const slot of labelSlots.get(pattern.key) || []) {
        const raw = values[slot];
        let localized = translateMessage(raw, lang, depth + 1);
        if (localized === raw && raw === raw.toLowerCase()) {
          const capitalized = raw.charAt(0).toUpperCase() + raw.slice(1);
          localized = translateMessage(capitalized, lang, depth + 1);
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

export function hasTranslation(text) {
  const raw = String(text ?? '');
  return translateMessage(raw, 'en') !== raw || translateMessage(raw, 'sr') !== raw || translateMessage(raw, 'sr-cyrl') !== raw;
}
