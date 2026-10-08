// Local fixture only: no real game, account, room or filesystem mutations.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
const require = createRequire('C:/Users/Chill/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright/package.json');
const { chromium } = require('playwright');
const browser = await chromium.launch({headless:true});
const proof = new URL('./_work183/', import.meta.url);
await mkdir(proof, {recursive:true});
const context = await browser.newContext({viewport:{width:900,height:600}});
const page = await context.newPage();
const errors = [];
page.on('pageerror', error => errors.push(error.message));
await page.addInitScript(() => {
  if (!localStorage.getItem('selected_version')) {
    localStorage.setItem('selected_version','1.16.5');
    localStorage.setItem('selected_loaders_by_version',JSON.stringify({'1.16.5':'forge'}));
    localStorage.setItem('chill_theme','spring');
  }
});
try {
  await page.goto('http://127.0.0.1:4179');
  await page.waitForFunction(() => document.querySelector('#loader-select').value === 'forge');
  await page.waitForFunction(() => document.querySelector('#loader-select').options.length >= 3);
  assert.equal(await page.locator('#version-select').inputValue(),'1.16.5');
  await page.locator('#loader-select').selectOption('fabric',{force:true});
  await page.locator('#version-select').selectOption('1.21.1',{force:true});
  await page.waitForFunction(() => document.querySelector('#loader-select').options.length >= 3);
  await page.locator('#loader-select').selectOption('forge',{force:true});
  await page.locator('#version-select').selectOption('1.16.5',{force:true});
  assert.equal(await page.locator('#loader-select').inputValue(),'fabric');
  await page.reload();
  await page.waitForFunction(() => document.querySelector('#loader-select').value === 'fabric');
  await page.waitForFunction(() => document.querySelector('#loader-select').options.length >= 3);
  await page.locator('#loader-select').selectOption('forge',{force:true});
  await page.evaluate(async () => { const versions = await import('/js/versions.js'); await versions.refreshInstalledVersions(); await versions.initVersions(); });
  await page.waitForFunction(() => document.querySelector('#loader-select').options.length >= 3);
  assert.equal(await page.locator('#loader-select').inputValue(),'forge');

  await page.locator('#loader-select + .custom-select-trigger').click();
  const overflow = await page.locator('#loader-select-menu .custom-select-action').evaluateAll(items => items.map(item => {
    const box=item.getBoundingClientRect(), text=item.querySelector('.select-item-label').getBoundingClientRect();
    return {label:item.textContent, contained:text.top>=box.top && text.bottom<=box.bottom && text.left>=box.left && text.right<=box.right};
  }));
  assert(overflow.every(item=>item.contained),JSON.stringify(overflow));
  await page.screenshot({path:fileURLToPath(new URL('type-menu.png',proof))});
  await page.getByText('CurseForge · моды и сборки',{exact:true}).click();
  await page.waitForSelector('#modal-mods:not(.hidden)');
  await page.getByText('Just Enough Items (JEI)',{exact:true}).waitFor();
  assert.equal(await page.locator('#content-provider').inputValue(),'curseforge');
  assert.equal(await page.locator('#loader-select').inputValue(),'forge');
  await page.locator('#modal-mods-close').click();
  await page.locator('#loader-select + .custom-select-trigger').click();
  await page.getByText('Плагины · свой сервер',{exact:true}).click();
  await page.waitForSelector('#server-panel:not(.hidden)');
  assert.equal(await page.locator('#loader-select').inputValue(),'forge');
  await page.locator('#modal-mods-close').click();

  await page.locator('#btn-settings').click();
  assert.equal(await page.locator('#launcher-behavior').inputValue(),'hide_restore');
  await page.locator('#launcher-behavior').selectOption('keep',{force:true});
  await page.locator('#modal-settings-close').click();
  await page.locator('#btn-settings').click();
  assert.equal(await page.locator('#launcher-behavior').inputValue(),'hide_restore');
  await page.locator('#launcher-behavior').selectOption('hide_exit',{force:true});
  await page.locator('#btn-settings-save').click();
  await page.waitForSelector('#modal-settings',{state:'hidden'});
  await page.reload();
  await page.waitForFunction(() => document.querySelector('#loader-select').value === 'forge');
  await page.locator('#btn-settings').click();
  assert.equal(await page.locator('#launcher-behavior').inputValue(),'hide_exit');
  await page.locator('#settings-behavior-heading').scrollIntoViewIfNeeded();
  await page.screenshot({path:fileURLToPath(new URL('game-settings.png',proof))});
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  assert.deepEqual(errors,[]);
  await writeFile(new URL('ui-proof.json',proof), JSON.stringify({viewport:{width:900,height:600},menu:overflow,errors,checks:['per-version-loader','reload','catalog-refresh','curseforge-shortcut','plugin-shortcut','settings-discard','settings-save-and-reload']},null,2));
  console.log('Browser fixture checks passed: persistence, menu bounds, catalogs and settings; 900x600.');
} finally { await browser.close(); }
