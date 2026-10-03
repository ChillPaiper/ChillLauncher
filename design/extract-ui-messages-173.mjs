// One-time inventory of launcher-owned UI strings. Uses Node's bundled parser.
import { createRequire } from 'node:module';
import { readFileSync, writeFileSync, readdirSync } from 'node:fs';
const require = createRequire(import.meta.url);
const { parse } = require('internal/deps/acorn/acorn/dist/acorn');
const messages = new Set();
const russian = /[А-Яа-яЁё]/;
const decode = text => text.replaceAll('&amp;', '&').replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&quot;', '"').replaceAll('&#39;', "'").replaceAll('&nbsp;', '\u00a0');
function add(text) {
  text = decode(text.trim());
  if (russian.test(text)) messages.add(text);
}
function html(text) {
  text = text.replace(/<!--[\s\S]*?-->/g, '');
  for (const match of text.matchAll(/(?:title|placeholder|aria-label|alt)="([^"]*)"/g)) add(match[1]);
  for (const part of text.split(/<[^>]*>/g)) add(part);
}
function walk(node, visitor) {
  if (!node || typeof node !== 'object') return;
  if (node.type) visitor(node);
  for (const value of Object.values(node)) {
    if (Array.isArray(value)) value.forEach(child => walk(child, visitor));
    else if (value?.type) walk(value, visitor);
  }
}
for (const name of readdirSync('src/js').filter(name => name.endsWith('.js') && !name.endsWith('.test.js') && !['i18n.js', 'locale-messages.js', 'locale-translate.js'].includes(name))) {
  const source = readFileSync('src/js/' + name, 'utf8');
  const ast = parse(source, { ecmaVersion: 'latest', sourceType: 'module' });
  walk(ast, node => {
    let text;
    if (node.type === 'Literal' && typeof node.value === 'string') text = node.value;
    if (node.type === 'TemplateLiteral') text = node.quasis.map((q, i) => q.value.cooked + (i < node.expressions.length ? `{${i}}` : '')).join('');
    if (!text || !russian.test(text)) return;
    if (/<\/?[a-z][\s>]/i.test(text) || text.includes('</') || text.includes('<span')) html(text);
    else add(text);
  });
}
html(readFileSync('src/index.html', 'utf8'));
writeFileSync('design/_work173-ui-messages.json', JSON.stringify([...messages].sort(), null, 2) + '\n');
console.log('Launcher UI messages:', messages.size);
