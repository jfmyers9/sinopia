import { expect, test } from '@playwright/test';
import { dictionary } from './dictionary-fixture.mjs';

test.use({ hasTouch: true, isMobile: true });

const text = 'Sea\nTide\n' + 'On the day the sea went missing, Nell heard the harbour bell.\n'.repeat(100);

async function reader(page) {
  await page.goto('/');
  await expect(page.locator('#content')).not.toBeEmpty();
  await page.locator('#file').setInputFiles({ name: 'sea.txt', mimeType: 'text/plain', buffer: Buffer.from(text) });
  await expect(page.locator('#content')).toContainText('Sea Tide');
  await expect(page.locator('#progress')).toBeInViewport({ ratio: 1 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth &&
    document.documentElement.scrollHeight <= innerHeight)).toBe(true);
  const cdp = await page.context().newCDPSession(page);
  const send = (type, ...touchPoints) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints });
  const box = await page.locator('canvas').boundingBox();
  const at = (fx, fy = .5) => ({ x: box.x + fx * box.width, y: box.y + fy * box.height });
  const tap = (fx, fy) => {
    const { x, y } = at(fx, fy);
    return page.touchscreen.tap(x, y);
  };
  async function swipe(from, to) {
    await send('touchStart', from);
    await send('touchMove', to);
    await send('touchEnd');
  }
  async function hold(point) {
    await send('touchStart', point);
    // Real elapsed time exercises the native long-press context menu too.
    await page.waitForTimeout(575);
    await send('touchEnd');
  }
  return { send, at, tap, swipe, hold };
}

test('primary taps and swipes turn once, center controls preserve progress and the turn count', async ({ page }) => {
  const { tap, at, swipe } = await reader(page);
  const number = page.locator('#number');
  const saved = () => page.evaluate(() => Object.entries(localStorage).filter(([k]) => k.startsWith('sinopia:progress:')));
  await tap(.9);
  await expect(number).toHaveText(/^Page 2\b/);
  await tap(.1);
  await expect(number).toHaveText(/^Page 1\b/);
  await swipe(at(.7), at(.3));
  await expect(number).toHaveText(/^Page 2\b/);
  await swipe(at(.3), at(.7));
  await expect(number).toHaveText(/^Page 1\b/);
  await tap(.81);
  const progress = await saved();
  expect(progress).toHaveLength(1);

  await tap(.5);
  const settings = page.locator('#settings');
  await expect(settings).toBeVisible();
  await expect(settings.getByLabel('Font')).toBeInViewport();
  const size = Number(await page.locator('#size').textContent());
  await settings.getByRole('button', { name: 'Larger text' }).tap();
  await expect(page.locator('#size')).toHaveText(String(size + 1));
  await page.getByRole('button', { name: 'Reading settings' }).tap();
  await tap(.5, .9);
  const dialog = page.getByRole('dialog');
  await expect(dialog).toHaveAccessibleName('Library');
  await dialog.getByRole('button', { name: 'Close' }).tap();
  await tap(.5, .12);
  const statistics = settings.getByRole('button', { name: 'Reading statistics' });
  await expect(statistics).toBeInViewport();
  await statistics.tap();
  await expect(dialog).toHaveAccessibleName('Reading statistics');
  await expect(dialog.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('5');
  await dialog.getByRole('button', { name: 'Close' }).tap();
  expect(await saved()).toEqual(progress);
});

test('cancelled, off-page, stale, multi-contact and out-and-back drags have no page action', async ({ page }) => {
  const { send, at, swipe, hold } = await reader(page);
  const start = at(.85);
  await send('touchStart', start);
  await send('touchCancel');
  await swipe(start, at(.5, .1));
  await swipe(start, at(-.03));
  await send('touchStart', start);
  await send('touchMove', at(.65));
  await send('touchMove', start);
  await page.waitForTimeout(550);
  await send('touchEnd');
  await send('touchStart', { ...start, id: 1 });
  await send('touchStart', { ...start, id: 1 }, { ...at(.4), id: 2 });
  await send('touchEnd');
  await hold(at(.9, .015)); // empty area on the short first line
  await expect(page.locator('#number')).toHaveText(/^Page 1\b/);
  await expect(page.getByRole('dialog')).toBeHidden();
  await expect(page.locator('#settings')).toBeHidden();

  await send('touchStart', start);
  await page.keyboard.press('ArrowRight');
  await send('touchEnd');
  await expect(page.locator('#number')).toHaveText(/^Page 2\b/);
});

test('touch-sized controls and scrolling a BookOrbit list never acquire a book or turn a page', async ({ page }) => {
  const { tap, swipe } = await reader(page);
  let downloads = 0;
  await page.route('**/api/v1/opds/*', route => { downloads++; return route.abort(); });
  await page.route('**/api/v1/opds', route => route.fulfill({
    contentType: 'application/atom+xml',
    body: '<feed xmlns="http://www.w3.org/2005/Atom">' +
      Array.from({ length: 24 }, (_, i) => '<entry><title>Volume ' + i + '</title>' +
        '<link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/api/v1/opds/' +
        i + '/download"/></entry>').join('') + '</feed>',
  }));
  const dialog = page.getByRole('dialog');
  const button = name => dialog.getByRole('button', { name });
  async function checkTargets() {
    const small = await page.locator('button:visible, select:visible, input[type=search]:visible').evaluateAll(nodes =>
      nodes.filter(node => node.offsetHeight < 44 || node.offsetWidth < 44).map(node => node.id || node.textContent));
    expect(small).toEqual([]);
    expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  }
  await tap(.5, .9);
  await button('Add current book').tap();
  await expect(button('In library')).toBeVisible();
  await checkTargets();
  await button('BookOrbit').tap();
  await button('Browse catalog').tap();
  const first = button('Import Volume 0');
  await expect(first).toBeVisible();
  await checkTargets();
  const box = await first.boundingBox();
  const x = box.x + box.width / 2;
  await swipe({ x, y: box.y + 35 }, { x, y: box.y - 90 });
  await expect.poll(() => dialog.evaluate(el => el.scrollTop)).toBeGreaterThan(40);
  expect(downloads).toBe(0);
  await button('Close').tap();
  await expect(page.locator('#number')).toHaveText(/^Page 1\b/);
});

test('holding the rendered second word selects it and looks it up through loading and reopen', async ({ page }) => {
  const { hold, send } = await reader(page);
  // Locate ink in the second row of the actual canvas, independently of the
  // text layout API, CSS scale, selected font size and OS device pixel ratio.
  const word = await page.locator('canvas').evaluate(canvas => {
    const { width, height } = canvas;
    const pixels = canvas.getContext('2d').getImageData(0, 0, width, height).data;
    const rows = [];
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        if (pixels[(y * width + x) * 4 + 3] < 64) continue;
        const last = rows.at(-1);
        if (!last || y > last.bottom + 3) rows.push({ top: y, bottom: y, right: x });
        else Object.assign(last, { bottom: y, right: Math.max(last.right, x) });
      }
      if (rows.length > 2) break;
    }
    const { left, top, width: w, height: h } = canvas.getBoundingClientRect();
    return { x: left + rows[1].right * .65 * w / width, y: top + (rows[1].top + rows[1].bottom) * .5 * h / height };
  });
  const dialog = page.getByRole('dialog', { name: 'Dictionary' });
  await send('touchStart', word);
  await send('touchMove', { x: word.x + 90, y: word.y });
  await send('touchMove', word);
  await page.waitForTimeout(550);
  await send('touchEnd');
  await expect(dialog).toBeHidden();
  await hold(word);
  await expect(dialog.getByLabel('Word on this page')).toHaveValue('Tide');
  const [chooser] = await Promise.all([
    page.waitForEvent('filechooser'), dialog.getByRole('button', { name: 'Choose files' }).tap(),
  ]);
  await chooser.setFiles(dictionary('Coast', 'Ocean'));
  await expect(dialog.locator('.dictionary-result')).toHaveText('Ocean tide');
  await expect(dialog.locator('.dictionary-result')).toBeInViewport();
  await dialog.getByRole('button', { name: 'Close' }).tap();
  await hold(word);
  await expect(dialog.locator('.dictionary-result')).toHaveText('Ocean tide');
  await expect(dialog.locator('.dictionary-result')).toBeInViewport();
  await dialog.getByRole('button', { name: 'Close' }).tap();
  await expect(page.locator('#number')).toHaveText(/^Page 1\b/);
});
