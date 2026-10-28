import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { mkdir } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
// playwright-core lives with the toolchain (CHILL_TOOLS); the browser is any local Chromium.
const tools = process.env.CHILL_TOOLS || 'D:/DlyaClode';
const require = createRequire(`${tools}/node-tools/node_modules/playwright-core/package.json`);
const { chromium } = require('playwright-core');
const executablePath = process.env.CHILL_BROWSER || 'C:/chrome-win/Chromium.exe';
const base = process.argv[2] || 'http://127.0.0.1:4185';
const proof = new URL('./_work190/', import.meta.url);
await mkdir(proof, { recursive:true });
const browser = await chromium.launch({ headless:true, executablePath });
const errors = [];
const distro = (page, value) => page.locator(`.distro-options label:has(input[value="${value}"])`).click();
try {
  const page = await browser.newPage({ viewport:{width:1280,height:1000} });
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(base);
  await page.waitForFunction(() => document.getElementById('download-detail').textContent.includes('1.9.0'));
  assert.match(await page.locator('#download-primary').getAttribute('href'), /ChillLauncher-Setup-1\.9\.0\.exe/);
  await page.screenshot({path:fileURLToPath(new URL('site-windows.png', proof)), fullPage:true});
  await page.locator('.os-options label').nth(1).click();
  await distro(page, 'debian');
  assert.match(await page.locator('#download-primary').getAttribute('href'), /ChillLauncher-1\.9\.0-linux-amd64\.deb$/);
  assert.equal(await page.locator('#install-command').textContent(), 'sudo apt install ./ChillLauncher-1\.9\.0-linux-amd64.deb');
  assert.equal(await page.locator('#linux-install-guide').isVisible(), true);
  await page.screenshot({path:fileURLToPath(new URL('site-linux.png', proof)), fullPage:true});
  await distro(page, 'arch');
  assert.match(await page.locator('#download-primary').getAttribute('href'), /\.pkg\.tar\.zst$/);
  assert.match(await page.locator('#install-command').textContent(), /^sudo pacman -U/);
  await distro(page, 'appimage');
  assert.match(await page.locator('#download-primary').getAttribute('href'), /\.AppImage$/);
  assert.equal(await page.locator('#download-secondary').isVisible(), false);
  for (const width of [320,375,900,1280]) {
    await page.setViewportSize({width,height:1000});
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `overflow at ${width}px`);
  }
  await page.setViewportSize({width:375,height:900});
  await distro(page, 'debian');
  await page.screenshot({path:fileURLToPath(new URL('site-mobile-linux.png', proof)), fullPage:true});
  await page.locator('.os-options label').nth(0).click();
  // The Linux blocks fold shut before they hide.
  await page.locator('#linux-family-row').waitFor({state:'hidden', timeout:3000});
  await page.locator('#linux-install-guide').waitFor({state:'hidden', timeout:3000});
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
