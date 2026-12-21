import { expect, test } from '@playwright/test';

const id = '9ad7e5a436520384';
const key = 'sinopia:progress:' + id;
const filename = id + '.position';

function review(page) {
  const button = name => page.getByRole('button', { name, exact: true });
  const dialog = page.getByRole('dialog', { name: 'Import reading position' });
  return {
    dialog, button,
    saved: () => page.evaluate(key => localStorage.getItem(key), key),
    history: () => page.evaluate(id => localStorage.getItem('sinopia:statistics:v1:' + id), id),
    async open() {
      await button('Reading settings').click();
      await button('Import reading position').press('Enter');
      await expect(dialog).toBeVisible();
      await expect(dialog).toContainText(filename);
    },
    async choose(record = '2:1:19', name = filename) {
      const [chooser] = await Promise.all([
        page.waitForEvent('filechooser'), button('Choose position file').press('Space'),
      ]);
      await chooser.setFiles({ name, mimeType: 'application/octet-stream', buffer: Buffer.from(record) });
    },
    async apply() {
      await expect(button('Use position')).toBeEnabled();
      await button('Use position').press('Enter');
      await expect(dialog).toBeHidden();
    },
  };
}

test('EPUB import previews, cancels, restores and undoes an interior byte without a turn, then survives reload', async ({ page }) => {
  const { dialog, button, saved, history, open, choose, apply } = review(page);
  const content = page.locator('#content');
  await page.goto('/?sample=epub');
  await expect(content).toContainText('The Harbour Bell');
  await page.getByRole('combobox', { name: 'Go to chapter' }).selectOption({ label: 'The Green Buoy' });
  await button('Next page').click();
  await expect(page.locator('#number')).toHaveText(/^Ch\. 2 · Page 2\b/);
  const before = await saved();
  const passage = await content.textContent();
  await open();
  const stats = await history();
  expect(stats).toBeTruthy();
  await choose();
  await expect(dialog).toContainText('Chapter 2 · The Green Buoy · Byte 19');
  await expect(dialog.getByRole('blockquote')).toContainText('Dad');
  expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await expect(content).toHaveText(passage);
  expect(await saved()).toBe(before);
  await button('Cancel').click();
  await expect(dialog).toBeHidden();
  await expect(button('Reading settings')).toBeFocused();
  expect(await saved()).toBe(before);
  expect(await history()).toBe(stats);
  await open();
  const checkpoint = await history();
  await choose();
  await apply();
  await expect(content).toContainText('Dad');
  expect(await saved()).toBe('2:1:19');
  expect(await history()).toBe(checkpoint);
  await open();
  const undoCheckpoint = await history();
  await button('Undo last import').click();
  await expect(dialog).toContainText('Previous position');
  expect(await saved()).toBe('2:1:19');
  await apply();
  await expect(content).toHaveText(passage);
  expect(await saved()).toBe(before);
  expect(await history()).toBe(undoCheckpoint);
  await open();
  await expect(button('Undo last import')).toBeHidden();
  await choose();
  await apply();
  await page.reload();
  await expect(content).toContainText('Dad');
  await open();
  await expect(dialog).toContainText('Chapter 2 · The Green Buoy · Byte 19');
  await expect(button('Undo last import')).toBeHidden();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await page.keyboard.press('s');
  const turns = page.locator('div:has(> dt:text-is("Page turns")) > dd');
  await expect(turns).toHaveText('1');
  await page.keyboard.press('Escape');
  await button('Next page').click();
  await page.keyboard.press('s');
  await expect(turns).toHaveText('2');
});

test('wrong, damaged, stale and unwritable positions leave the active book untouched', async ({ page }) => {
  const { dialog, button, saved, open, choose } = review(page);
  const content = page.locator('#content');
  await page.goto('/');
  await expect(content).not.toBeEmpty();
  await button('Reading settings').click();
  await expect(button('Import reading position')).toBeHidden();
  await page.goto('/?sample=epub');
  await expect(content).toContainText('The Harbour Bell');
  await open();
  await choose('2:1:19', '0000000000000000.position');
  await expect(dialog).toContainText('filename must match');
  await expect(button('Use position')).toBeDisabled();
  await choose('2:1:17');
  await expect(dialog).toContainText('invalid');
  await expect(button('Use position')).toBeDisabled();
  await choose();
  await expect(button('Use position')).toBeEnabled();
  await choose('2:1:999999');
  await expect(dialog).toContainText('invalid');
  await expect(button('Use position')).toBeDisabled();
  expect(await saved()).toBeNull();
  await choose();
  await expect(button('Use position')).toBeEnabled();
  const height = await page.locator('canvas').evaluate(el => el.height);
  await page.setViewportSize({ width: page.viewportSize().width, height: 520 });
  await expect.poll(() => page.locator('canvas').evaluate(el => el.height)).not.toBe(height);
  await expect(content).toContainText('The Harbour Bell');
  const passage = await content.textContent();
  await button('Use position').click();
  await expect(dialog).toContainText('layout changed');
  expect(await saved()).toBeNull();
  await choose();
  await expect(button('Use position')).toBeEnabled();
  await page.evaluate(key => localStorage.setItem(key, '2:2:10'), key);
  await button('Use position').click();
  await expect(dialog).toContainText('saved position changed');
  await expect(content).toHaveText(passage);
  expect(await saved()).toBe('2:2:10');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await page.evaluate(key => {
    localStorage.removeItem(key);
    const save = Storage.prototype.setItem;
    Storage.prototype.setItem = function (name, value) {
      if (name === key) throw new DOMException('Full', 'QuotaExceededError');
      return save.call(this, name, value);
    };
  }, key);
  await open();
  await choose();
  await button('Use position').click();
  await expect(dialog).toContainText('Could not save');
  await expect(content).toHaveText(passage);
  expect(await saved()).toBeNull();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await button('Next page').click();
  await expect(content).not.toHaveText(passage);
});
