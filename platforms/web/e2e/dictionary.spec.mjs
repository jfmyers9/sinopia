import { expect, test } from '@playwright/test';

function dictionary(name, prefix) {
  const index = [];
  const data = [];
  let offset = 0;
  for (const key of ['Reader’s', 'sea', 'tide', 'ÉCOLE']) {
    const bytes = Buffer.from(prefix + ' ' + key);
    const fields = Buffer.alloc(8);
    fields.writeUInt32BE(offset);
    fields.writeUInt32BE(bytes.length, 4);
    index.push(Buffer.from(key + '\0'), fields);
    data.push(bytes);
    offset += bytes.length;
  }
  const idx = Buffer.concat(index);
  const ifo = Buffer.from("StarDict's dict ifo file\nversion=3.0.0\nwordcount=4\nidxfilesize=" +
    idx.length + '\nbookname=' + name + '\nsametypesequence=m\n');
  return Object.entries({ ifo, idx, dict: Buffer.concat(data) }).map(([ext, buffer]) => ({
    name: name + '.' + ext, mimeType: 'application/octet-stream', buffer,
  }));
}

function controls(page) {
  const dialog = page.getByRole('dialog', { name: 'Dictionary' });
  const button = name => dialog.getByRole('button', { name, exact: true });
  const source = dialog.getByRole('combobox', { name: 'Dictionary source' });
  const words = dialog.getByRole('combobox', { name: 'Word on this page' });
  const result = dialog.locator('.dictionary-result');
  async function pick(action, files) {
    const [chooser] = await Promise.all([
      page.waitForEvent('filechooser'), button(action).press('Enter'),
    ]);
    await chooser.setFiles(files);
  }
  async function find(word, expected) {
    await words.selectOption(word);
    await expect(result).toBeEmpty();
    await button('Look up').press('Space');
    await expect(result).toHaveText(expected);
  }
  return { dialog, button, source, words, result, pick, find };
}

test('four local sources switch, replace and remove without changing the page, history or storage', async ({ page }) => {
  const { dialog, button, source, words, result, pick, find } = controls(page);
  const content = page.locator('#content');
  await page.goto('/');
  await expect(content).not.toBeEmpty();
  await page.locator('#file').setInputFiles({
    name: 'passages.txt', mimeType: 'text/plain',
    buffer: Buffer.from('Sea Tide ÉCOLE Reader’s. '.repeat(300)),
  });
  await expect(content).toContainText('ÉCOLE');
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('#number')).toHaveText(/^Page 2\b/);
  const passage = await content.textContent();
  const pixels = await page.locator('canvas').evaluate(el => el.toDataURL());
  await page.keyboard.press('d');
  await expect(dialog).toBeVisible();
  const saved = () => page.evaluate(() => Object.entries(localStorage).sort());
  const snapshot = await saved();
  const traffic = [];
  page.on('request', request => traffic.push(request.url()));
  await pick('Choose files', dictionary('Coast', 'First'));
  await expect(source).toHaveValue('0');
  await find('Sea', 'First sea');
  await find('Tide', 'First tide');
  await find('ÉCOLE', 'First ÉCOLE');
  await find('Reader’s', 'First Reader’s');
  for (const [i, name] of ['Port', 'Port', 'Long'.repeat(50)].entries()) {
    await pick('Add dictionary', dictionary(name, 'Set ' + (i + 2)));
    await expect(source).toHaveValue(String(i + 1));
    await expect(result).toBeEmpty();
    await find('Sea', 'Set ' + (i + 2) + ' sea');
  }
  await expect(button('Add dictionary')).toBeDisabled();
  expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await source.press('3');
  await expect(source).toHaveValue('2');
  await expect(words).toHaveValue('Sea');
  await expect(result).toBeEmpty();
  await button('Look up').click();
  await expect(result).toHaveText('Set 3 sea');
  const bad = dictionary('Broken', 'Invalid');
  bad[1].buffer = Buffer.from('invalid');
  await pick('Replace files', bad);
  await expect(result).toContainText(/Invalid|Damaged/);
  await expect(source).toHaveValue('2');
  await find('Tide', 'Set 3 tide');
  await pick('Replace files', dictionary('River', 'New'));
  await expect(source.getByRole('option', { name: '3 · River' })).toHaveCount(1);
  await find('Tide', 'New tide');
  await button('Remove dictionary').press('Enter');
  await expect(source).toBeFocused();
  await expect(result).toBeEmpty();
  await expect(button('Add dictionary')).toBeEnabled();
  await find('Sea', 'Set 4 sea');
  expect(await saved()).toEqual(snapshot);
  expect(traffic).toEqual([]);
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(content).toHaveText(passage);
  expect(await page.locator('canvas').evaluate(el => el.toDataURL())).toBe(pixels);
  await page.keyboard.press('d');
  await expect(source).toHaveValue('2');
  await expect(result).toBeEmpty();
  await find('Sea', 'Set 4 sea');
  await page.keyboard.press('Escape');
  await page.keyboard.press('s');
  await expect(page.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('1');
  await page.reload();
  await expect(content).not.toBeEmpty();
  await page.keyboard.press('d');
  await expect(button('Choose files')).toBeVisible();
  await expect(source).toBeHidden();
  await expect(button('Look up')).toBeDisabled();
});

test('cancel during a replacement read preserves the selected source and suppresses a late result', async ({ page }) => {
  const { dialog, button, source, result, pick, find } = controls(page);
  await page.goto('/?sample=epub');
  await expect(page.locator('#content')).toContainText('The Harbour Bell');
  await page.keyboard.press('d');
  await pick('Choose files', dictionary('Coast', 'First'));
  await find('sea', 'First sea');
  await page.evaluate(() => {
    const slice = File.prototype.slice;
    File.prototype.slice = function (...args) {
      const chunk = slice.apply(this, args);
      if (this.name === 'Late.dict') {
        const bytes = chunk.arrayBuffer();
        chunk.arrayBuffer = () => new Promise(resolve => { window.releaseRead = () => resolve(bytes); });
      }
      return chunk;
    };
  });
  await pick('Replace files', dictionary('Late', 'Late'));
  await page.waitForFunction(() => !!window.releaseRead);
  await expect(button('Look up')).toBeDisabled();
  await button('Cancel import').press('Space');
  await expect(source).toBeFocused();
  await expect(dialog).toContainText('Import cancelled');
  await find('sea', 'First sea');
  await page.evaluate(() => window.releaseRead());
  await expect(result).toHaveText('First sea');
  await expect(source.getByRole('option', { name: '1 · Coast' })).toHaveCount(1);
  await button('Remove dictionary').click();
  await expect(button('Choose files')).toBeFocused();
  await expect(source).toBeHidden();
  await expect(result).toBeEmpty();
  await expect(button('Look up')).toBeDisabled();
});
