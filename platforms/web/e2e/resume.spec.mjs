import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';

const epub = readFileSync(new URL('../../../examples/the-tide-clock.epub', import.meta.url));

async function upload(page, name, buffer = epub) {
  const [chooser] = await Promise.all([
    page.waitForEvent('filechooser'),
    page.getByRole('button', { name: 'Open file' }).click(),
  ]);
  await chooser.setFiles({ name, mimeType: 'application/epub+zip', buffer });
}

async function expectPosition(page, chapter, number) {
  const slider = page.getByRole('slider', { name: 'Go to page in chapter' });
  await expect(slider).toHaveAttribute('aria-valuetext', new RegExp(`^Ch\\. ${chapter} · Page ${number}\\b`));
}

async function frame(canvas) {
  const image = await canvas.evaluate(element => element.toDataURL());
  return createHash('sha256').update(image).digest('hex');
}

async function enlarge(page) {
  const settings = page.getByRole('button', { name: 'Reading settings' });
  await settings.click();
  await page.getByRole('button', { name: 'Larger text' }).click();
  await page.keyboard.press('Escape');
  await expect(settings).toHaveAttribute('aria-expanded', 'false');
}

test('resumes a renamed EPUB after reflow and reload', async ({ page }) => {
  const content = page.locator('#content');
  const canvas = page.locator('canvas');
  const chapters = page.getByRole('combobox', { name: 'Go to chapter' });

  await page.goto('/');
  await expect(content).not.toBeEmpty();
  await upload(page, 'original.epub');
  await expectPosition(page, 1, 1);
  await chapters.selectOption({ label: 'The Green Buoy' });
  await expectPosition(page, 2, 1);
  await page.getByRole('button', { name: 'Next page' }).click();
  await expectPosition(page, 2, 2);

  const originalText = await content.textContent();
  const passage = originalText.trim().split(/\s+/).slice(0, 3).join(' ');
  expect(passage).not.toBe('');
  expect(await canvas.evaluate(element => {
    const { data } = element.getContext('2d').getImageData(0, 0, element.width, element.height);
    return data.some((value, index) => index % 4 === 3 && value > 0);
  })).toBe(true);
  const originalFrame = await frame(canvas);

  await enlarge(page);
  await expect(content).toContainText(passage);
  await expect(chapters).toHaveValue('1');
  await expect.poll(() => frame(canvas)).not.toBe(originalFrame);
  const enlargedText = await content.textContent();
  const enlargedFrame = await frame(canvas);

  await page.reload();
  await expect(page.getByRole('slider', { name: 'Go to page', exact: true })).toBeVisible();
  await expect(chapters).toBeHidden();
  await upload(page, 'renamed.epub');
  await expectPosition(page, 2, 2);
  await expect(content).toHaveText(originalText);
  await expect.poll(() => frame(canvas)).toBe(originalFrame);

  // Text size is a page setting. Reapplying it should show the same reflowed page.
  await enlarge(page);
  await expect(content).toHaveText(enlargedText);
  await expect.poll(() => frame(canvas)).toBe(enlargedFrame);
});

test('keeps the current page usable after opening a damaged EPUB', async ({ page }) => {
  const content = page.locator('#content');
  const canvas = page.locator('canvas');
  await page.goto('/');
  await upload(page, 'original.epub');
  await expectPosition(page, 1, 1);
  const originalText = await content.textContent();
  const originalFrame = await frame(canvas);

  await upload(page, 'damaged.epub', Buffer.from('This is not an EPUB archive.'));
  await expect(page.getByRole('alert')).toHaveText('Invalid or damaged EPUB archive');
  await expectPosition(page, 1, 1);
  await expect(content).toHaveText(originalText);
  await expect.poll(() => frame(canvas)).toBe(originalFrame);

  await page.keyboard.press('ArrowRight');
  await expect(content).not.toHaveText(originalText);
  await expect.poll(() => frame(canvas)).not.toBe(originalFrame);
});
