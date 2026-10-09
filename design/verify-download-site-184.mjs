import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { mkdir } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
const require = createRequire('C:/Users/Chill/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright/package.json');
const { chromium } = require('playwright');
const base = process.argv[2] || 'http://127.0.0.1:4184';
const proof = new URL('./_work184/', import.meta.url);
await mkdir(proof, { recursive:true });
const browser = await chromium.launch({ headless:true });
const errors = [];
try {
  const page = await browser.newPage({ viewport:{width:1280,height:1000} });
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(base);
  await page.waitForFunction(() => document.getElementById('download-detail').textContent.includes('1.8.4'));
  assert.match(await page.locator('#download-primary').getAttribute('href'), /ChillLauncher-Setup-1\.8\.4\.exe/);
  await page.screenshot({path:fileURLToPath(new URL('site-windows.png', proof)), fullPage:true});
  await page.locator('.os-options label').nth(1).click();
  await page.locator('#linux-family').selectOption('debian');
  assert.match(await page.locator('#download-primary').getAttribute('href'), /ChillLauncher-1\.8\.4-linux-amd64\.deb$/);
  assert.equal(await page.locator('#install-command').textContent(), 'sudo apt install ./ChillLauncher-1.8.4-linux-amd64.deb');
  assert.equal(await page.locator('#linux-install-guide').isVisible(), true);
  await page.screenshot({path:fileURLToPath(new URL('site-linux.png', proof)), fullPage:true});
  await page.locator('#linux-family').selectOption('arch');
  assert.match(await page.locator('#download-primary').getAttribute('href'), /\.pkg\.tar\.zst$/);
  assert.match(await page.locator('#install-command').textContent(), /^sudo pacman -U/);
  await page.locator('#linux-family').selectOption('appimage');
  assert.match(await page.locator('#download-primary').getAttribute('href'), /\.AppImage$/);
  assert.equal(await page.locator('#download-secondary').isVisible(), false);
  for (const width of [320,375,900,1280]) {
    await page.setViewportSize({width,height:1000});
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `overflow at ${width}px`);
  }
  await page.setViewportSize({width:375,height:900});
  await page.locator('#linux-family').selectOption('debian');
  await page.screenshot({path:fileURLToPath(new URL('site-mobile-linux.png', proof)), fullPage:true});
  await page.locator('.os-options label').nth(0).click();
  assert.equal(await page.locator('#linux-family').isVisible(), false);
  assert.equal(await page.locator('#linux-install-guide').isVisible(), false);
  const linux = await browser.newContext();
  await linux.addInitScript(() => {
    Object.defineProperty(navigator, 'userAgentData', {get:()=>undefined});
    Object.defineProperty(navigator, 'platform', {get:()=> 'Linux x86_64'});
  });
  const linuxPage = await linux.newPage();
  await linuxPage.goto(base);
  await linuxPage.waitForFunction(() => document.getElementById('download-label').textContent === 'Скачать для Linux');
  assert.deepEqual(errors, []);
  console.log('OS picker, native installer links, installation instructions, Linux detection and responsive layout passed');
} finally { await browser.close(); }
