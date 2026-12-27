import { expect, test } from '@playwright/test';
import { fileURLToPath } from 'node:url';

const northern = fileURLToPath(new URL('../../../examples/northern-reach.epub', import.meta.url));
const key = 'sinopia:progress:25051ea91891ab55';
const anchor = '2:0:40'; // At half tide … in the middle of the first page.
test.use({ hasTouch: true });

async function open(page) {
  await page.goto('/');
  await expect(page.locator('#content')).not.toBeEmpty();
  await page.evaluate(([key, anchor]) => localStorage.setItem(key, anchor), [key, anchor]);
  await page.locator('#file').setInputFiles(northern);
  await expect(page.locator('#content')).toContainText('tide table');
  await page.context().setOffline(true);
  return {
    saved: () => page.evaluate(key => localStorage.getItem(key), key),
    button: name => page.getByRole('button', { name, exact: true }),
    dialog: page.getByRole('dialog'),
  };
}

test('note paragraphs use the book gap in CSS pixels', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('sinopia:preferences:v1:global',
    JSON.stringify({ size: 19, theme: 'paper', spacing: '0.39', paragraphGap: 24 })));
  const { button } = await open(page);
  await page.keyboard.press('p');
  await button('tide table').press('Enter');
  const paragraphs = page.locator('#note-text > span');
  await expect(paragraphs).toHaveCount(2);
  expect(await paragraphs.evaluateAll(([a, b]) =>
    b.getBoundingClientRect().top - a.getBoundingClientRect().bottom)).toBe(12);
});

test('keyboard note browsing stays offline and explicit jumps remember the precise passage', async ({ page }) => {
  const { saved, button, dialog } = await open(page);
  const content = page.locator('#content');
  const start = await content.textContent();
  const requests = [];
  page.on('request', request => requests.push(request.url()));
  await page.keyboard.press('p');
  await expect(dialog).toHaveAccessibleName('Notes & links');
  await button('tide table').press('Enter');
  await expect(dialog).toHaveAccessibleName('Footnote');
  await expect(dialog).toContainText('High water was marked in blue ink.');
  await expect(page.locator('#note-text > span').last()).toHaveCSS('margin-top', '0px');
  await expect(dialog.getByRole('heading')).toBeFocused();
  await button('Return to the bell').press('Enter');
  await expect(dialog).toHaveAccessibleName('Link');
  await expect(dialog).toContainText('At half tide');
  await button('Back').click();
  await expect(dialog).toHaveAccessibleName('Footnote');
  await expect(content).toHaveText(start);
  expect(await saved()).toBe(anchor);
  await button('Back').click();
  await expect(button('tide table')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(button('Reading settings')).toBeFocused();
  expect(await saved()).toBe(anchor);
  await button('Reading settings').click();
  await button('Notes & links').click();
  await button('tide table').click();
  await button('Go to passage').click();
  await expect(dialog).toBeHidden();
  await expect(content).toContainText('High water');
  const target = await saved();
  expect(target).toMatch(/^2:1:[1-9]\d*$/);
  await button('Back to previous passage').click();
  await expect(content).toHaveText(start);
  expect(await saved()).toBe(anchor);
  await page.keyboard.press(']');
  await expect(content).toContainText('High water');
  expect(await saved()).toBe(target);
  await page.keyboard.press('[');
  await expect(content).toHaveText(start);
  expect(await saved()).toBe(anchor);
  await page.keyboard.press('s');
  await expect(dialog.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('0');
  expect(requests).toEqual([]);
});

test('tapping the rendered underline opens a note and outside dismissal leaves progress alone', async ({ page }) => {
  const { saved, dialog } = await open(page);
  // Identify the first long horizontal run of ink on this fixture. Calibrate
  // against the real canvas so this exercises both physical viewport widths.
  const marker = await page.locator('canvas').evaluate(canvas => {
    const { width, height } = canvas;
    const { data } = canvas.getContext('2d').getImageData(0, 0, width, height);
    const rect = canvas.getBoundingClientRect();
    for (let y = 0; y < height; y++) {
      let count = 0;
      for (let x = 0; x < width; x++) {
        count = data[(y * width + x) * 4 + 3] > 120 ? count + 1 : 0;
        if (count === 36) return [
          rect.x + (x - 18) * rect.width / width,
          rect.y + (y - 15) * rect.height / height,
        ];
      }
    }
  });
  expect(marker).toBeTruthy();
  await page.touchscreen.tap(...marker);
  await expect(dialog).toHaveAccessibleName('Footnote');
  await expect(dialog).toContainText('High water');
  expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.touchscreen.tap(30, 12);
  await expect(dialog).toBeHidden();
  expect(await saved()).toBe(anchor);
  await expect(page.locator('#content')).toContainText('tide table');
});
