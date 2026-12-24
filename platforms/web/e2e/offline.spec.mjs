import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium, expect, test } from '@playwright/test';

const epub = {
  name: 'saved.epub', mimeType: 'application/epub+zip',
  buffer: readFileSync(new URL('../../../examples/the-tide-clock.epub', import.meta.url)),
};
const position = 'sinopia:progress:9ad7e5a436520384';
const settings = 'sinopia:preferences:v1:book:9ad7e5a436520384';
const publicAsset = /^\/(?:[\w.-]+\.(?:js|mjs|css|svg|html|wasm)|the-tide-clock\.(?:epub|txt))$/;
const button = (page, name) => page.getByRole('button', { name, exact: true });
const saved = page => page.evaluate(([key, prefs]) =>
  [localStorage.getItem(key), localStorage.getItem(prefs)], [position, settings]);

async function reopen(page) {
  await button(page, 'Library').click();
  await page.getByRole('button', { name: /^Open .*saved\.epub/ }).press('Enter');
  await expect(button(page, 'Library')).toBeFocused();
  await expect(page.locator('#content')).not.toBeEmpty();
}

test('second of two identically titled EPUBs resumes at its own byte and type across cold offline starts',
  async ({ baseURL, viewport }) => {
    // Use the simulator's second edition, including its distinct package ID.
    const edition = execFileSync('python3', ['-B', '-c', `
from navigation import other_edition
import io, sys
book = io.BytesIO()
other_edition(book)
sys.stdout.buffer.write(book.getvalue())
`], { cwd: new URL('../../../tests/conformance/', import.meta.url) });
    const profile = mkdtempSync(join(tmpdir(), 'sinopia-editions-'));
    const requests = [];
    let context;
    async function start(offline) {
      await context?.close();
      context = await chromium.launchPersistentContext(profile, { baseURL, viewport, offline });
      const page = context.pages()[0];
      let loading = true;
      context.on('request', request => {
        const url = new URL(request.url());
        if (!loading || url.origin !== baseURL || url.search ||
            (url.pathname !== '/' && !publicAsset.test(url.pathname))) {
          requests.push(request.url());
        }
      });
      const response = await page.goto('/');
      if (offline) expect(response.fromServiceWorker()).toBe(true);
      await expect(page.locator('#content')).not.toBeEmpty();
      if (!offline) {
        await button(page, 'Library').click();
        await button(page, 'Save reader offline').click();
        await expect(page.locator('#offline-status')).toContainText('Reader saved');
        await page.keyboard.press('Escape');
        await context.setOffline(true);
      }
      loading = false;
      return page;
    }
    const rows = page => page.getByRole('button', { name: /^Open The Tide Clock.*Sinopia/ });
    try {
      const setup = await start(false);
      for (const file of [epub, { ...epub, name: 'edition.epub', buffer: edition }]) {
        await setup.locator('#file').setInputFiles(file);
        await expect(setup.locator('#content')).toContainText(file === epub ? 'The Harbour Bell' : 'The Other Edition');
        await button(setup, 'Library').click();
        await button(setup, 'Add current book').click();
        await expect(button(setup, 'In library')).toBeVisible();
        await setup.keyboard.press('Escape');
      }

      const reading = await start(true);
      await button(reading, 'Library').click();
      await expect(rows(reading)).toHaveCount(2);
      await expect(rows(reading).nth(1)).toHaveAccessibleName(/saved\.epub/);
      await rows(reading).nth(1).press('Enter');
      const content = reading.locator('#content');
      await expect(content).toContainText('The Harbour Bell');
      expect(await saved(reading)).toEqual([null, null]);
      await reading.keyboard.press('PageDown');
      await expect(content).not.toContainText('The Harbour Bell');
      await reading.locator('#chapters').selectOption({ label: 'The Green Buoy' });
      await expect(content).toContainText('The Green Buoy');
      const [record, words] = viewport.width === 390
        ? ['2:1:225', 'her father putting down his cup.']
        : ['2:1:181', 'There was a pause, followed by'];
      await button(reading, 'Next page').click();
      expect((await saved(reading))[0]).toBe(record);
      expect((await content.textContent()).startsWith(words)).toBe(true);
      const size = Number(await reading.locator('#size').textContent());
      await button(reading, 'Reading settings').click();
      await reading.getByLabel('Use separate settings for this book').check();
      // Three steps put the saved byte inside the page at both widths.
      for (let i = 0; i < 3; i++) await button(reading, 'Larger text').click();
      await reading.keyboard.press('Escape');
      await expect(content).toContainText(words);
      const passage = await content.textContent();
      expect(passage.indexOf(words)).toBeGreaterThan(0);
      const committed = await saved(reading);
      expect(committed[0]).toBe(record);
      expect(JSON.parse(committed[1]).size).toBe(size + 3);
      await button(reading, 'Library').click();
      await expect(rows(reading).first()).toHaveAccessibleName(/saved\.epub/);
      await expect(rows(reading).first()).toHaveAttribute('aria-current', 'true');

      const resumed = await start(true);
      await button(resumed, 'Library').click();
      await expect(rows(resumed).first()).toHaveAccessibleName(/saved\.epub/);
      await rows(resumed).first().press('Enter');
      await expect(resumed.locator('#content')).toHaveText(passage);
      await expect(resumed.locator('#size')).toHaveText(String(size + 3));
      // Read the live anchor too. A stale storage value can hide a restore
      // that snapped to the beginning of the same page.
      await button(resumed, 'Reading settings').click();
      const download = resumed.waitForEvent('download');
      await button(resumed, 'Download reading position').click();
      const file = await download;
      expect(file.suggestedFilename()).toBe('9ad7e5a436520384.position');
      expect(readFileSync(await file.path(), 'utf8')).toBe(record);
      await resumed.keyboard.press('Escape');
      await button(resumed, 'Library').click();
      await rows(resumed).nth(1).press('Enter');
      await expect(resumed.locator('#content')).toContainText('The Other Edition');
      await expect(resumed.locator('#size')).toHaveText(String(size));
      const otherPosition = () => resumed.evaluate(() => localStorage.getItem('sinopia:progress:84e857a3b1690c2d'));
      expect(await otherPosition()).toBeNull();
      await resumed.keyboard.press('PageDown');
      expect(await otherPosition()).toMatch(/^2:/);
      expect(await saved(resumed)).toEqual(committed);
      await context.close();
      context = undefined;
      expect(requests).toEqual([]);
    } finally {
      await context?.close();
      rmSync(profile, { recursive: true, force: true });
    }
  });

test('cold offline restart uses only the committed passage and type after interrupted writes',
  async ({ baseURL, viewport }) => {
    const profile = mkdtempSync(join(tmpdir(), 'sinopia-web-'));
    const launch = offline => chromium.launchPersistentContext(profile, { baseURL, viewport, offline });
    let context;
    try {
      context = await launch(false);
      const first = context.pages()[0];
      await first.goto('/');
      await first.locator('#file').setInputFiles(epub);
      await expect(first.locator('#chapters')).toBeVisible();
      await button(first, 'Library').click();
      await button(first, 'Add current book').click();
      await expect(button(first, 'In library')).toBeVisible();
      expect(await first.evaluate(() => navigator.serviceWorker.getRegistrations().then(r => r.length))).toBe(0);
      await button(first, 'Save reader offline').press('Enter');
      await expect(first.locator('#offline-status')).toContainText('Reader saved');
      await first.keyboard.press('Escape');
      await first.locator('#chapters').selectOption({ label: 'The Green Buoy' });
      await button(first, 'Next page').click();
      await button(first, 'Reading settings').click();
      await first.getByLabel('Use separate settings for this book').check();
      await first.getByLabel('Font', { exact: true }).selectOption('sans');
      await first.keyboard.press('Escape');
      const committed = await saved(first);
      expect(committed[0]).toMatch(/^2:1:[1-9]\d*$/);
      expect(JSON.parse(committed[1]).face).toBe('sans');
      await expect(first.locator('#content')).not.toBeEmpty();
      const passage = await first.locator('#content').textContent();
      const frame = await first.locator('canvas').evaluate(el => el.toDataURL());

      // Block only the two reading records. Library and session writes still succeed.
      await first.evaluate(keys => {
        const write = Storage.prototype.setItem;
        Storage.prototype.setItem = function (key, value) {
          if (keys.includes(key)) throw new DOMException('Write failed', 'QuotaExceededError');
          return write.call(this, key, value);
        };
      }, [position, settings]);
      await first.locator('#chapters').selectOption({ label: 'The Other Key' });
      await expect(first.locator('#error')).toContainText('Local progress storage is unavailable');
      await button(first, 'Reading settings').click();
      await first.getByLabel('Font', { exact: true }).selectOption('serif');
      await expect(first.locator('#error')).toContainText('for this visit only');
      await first.keyboard.press('Escape');
      await first.locator('#file').setInputFiles({
        name: 'different.txt', mimeType: 'text/plain', buffer: Buffer.from('Different book.'),
      });
      await expect(first.locator('#content')).toHaveText('Different book.');
      await reopen(first);
      await expect(first.locator('#chapters')).toHaveValue('2');
      await expect(first.locator('#face')).toHaveValue('serif');
      expect(await saved(first)).toEqual(committed);

      await context.close();
      context = await launch(true);
      const second = context.pages()[0];
      const response = await second.goto('/');
      expect(response.fromServiceWorker()).toBe(true);
      await expect(second.locator('#content')).not.toBeEmpty();
      const cached = await second.evaluate(async () => {
        const [name] = await caches.keys();
        return (await (await caches.open(name)).keys()).map(request => request.url);
      });
      expect(cached).toContain(baseURL + '/sinopia_web_bg.wasm');
      for (const url of cached) {
        expect(new URL(url).origin).toBe(baseURL);
        expect(new URL(url).search).toBe('');
        expect(new URL(url).pathname).toMatch(publicAsset);
      }
      const requests = [];
      second.on('request', request => requests.push(request.url()));
      await reopen(second);
      await expect(second.locator('#content')).toHaveText(passage);
      await expect(second.locator('#face')).toHaveValue('sans');
      expect(await second.locator('canvas').evaluate((el, expected) => el.toDataURL() === expected, frame)).toBe(true);
      expect(await saved(second)).toEqual(committed);
      await second.keyboard.press('PageDown');
      expect((await saved(second))[0]).not.toEqual(committed[0]);
      expect(requests).toEqual([]);
    } finally {
      await context?.close();
      rmSync(profile, { recursive: true, force: true });
    }
  });

test('a missing sample and a failed offline install leave the keyboard and local reader usable',
  async ({ page, context }) => {
    await page.route('**/the-tide-clock.txt', route => route.abort());
    await page.goto('/');
    await expect(page.locator('#status')).toContainText('Choose Library');
    // Fail one asset partway through installation, then retry the full batch.
    await context.route('**/reader.css', route => route.abort());
    await page.keyboard.press('l');
    const install = button(page, 'Save reader offline');
    await install.press('Enter');
    await expect(page.locator('#offline-status')).toContainText('Could not save');
    await expect(install).toBeFocused();
    expect(await page.evaluate(async () => (await caches.match('reader.js')) === undefined)).toBe(true);
    await context.unroute('**/reader.css');
    await page.unroute('**/the-tide-clock.txt');
    await install.press('Enter');
    await expect(page.locator('#offline-status')).toContainText('Reader saved');
    await page.keyboard.press('Escape');
    await page.locator('#file').setInputFiles(epub);
    await expect(page.locator('#content')).toContainText('The Harbour Bell');
  });
