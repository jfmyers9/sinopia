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

test('resumes the last saved EPUB passage after reflow, an interrupted save and reload', async ({ page }) => {
  const content = page.locator('#content');
  const canvas = page.locator('canvas');
  const chapters = page.getByRole('combobox', { name: 'Go to chapter' });
  const key = 'sinopia:progress:9ad7e5a436520384';
  const saved = () => page.evaluate(key => localStorage.getItem(key), key);

  await page.goto('/');
  await expect(content).not.toBeEmpty();
  await upload(page, 'original.epub');
  await expectPosition(page, 1, 1);
  await chapters.selectOption({ label: 'The Green Buoy' });
  await expectPosition(page, 2, 1);
  await page.getByRole('button', { name: 'Next page' }).click();
  await expectPosition(page, 2, 2);
  const committed = await saved();
  expect(committed).toMatch(/^2:1:[1-9]\d*$/);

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
  expect(await saved()).toBe(committed);

  // Interrupt just the next progress write before it replaces the good
  // record. Settings, statistics and subsequent writes still work.
  await page.evaluate(key => {
    const save = Storage.prototype.setItem;
    Storage.prototype.setItem = function (name, value) {
      if (name === key) {
        Storage.prototype.setItem = save;
        window.interruptedPosition = value;
        throw new DOMException('Interrupted save', 'AbortError');
      }
      return save.call(this, name, value);
    };
  }, key);
  await chapters.selectOption({ label: 'The Other Key' });
  await expectPosition(page, 3, 1);
  await expect(content).toContainText('Her father opened the tin of oil.');
  await expect(page.locator('#error')).toContainText('Local progress storage is unavailable');
  expect(await page.evaluate(() => window.interruptedPosition)).toBe('2:2:0');
  expect(await saved()).toBe(committed);

  await page.reload();
  await expect(page.getByRole('slider', { name: 'Go to page', exact: true })).toBeVisible();
  await expect(chapters).toBeHidden();
  await upload(page, 'renamed.epub');
  await expectPosition(page, 2, 2);
  await expect(content).toHaveText(enlargedText);
  await expect.poll(() => frame(canvas)).toBe(enlargedFrame);
  expect(await saved()).toBe(committed);
  await chapters.selectOption({ label: 'The Other Key' });
  await expectPosition(page, 3, 1);
  expect(await saved()).toBe('2:2:0');
  await page.getByRole('button', { name: 'Reading statistics' }).click();
  await expect(page.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('1');
});

test('keyboard changes to the plain text font and margins survive restart with the same passage', async ({ page }) => {
  const content = page.locator('#content');
  const canvas = page.locator('canvas');
  const settings = page.getByRole('button', { name: 'Reading settings' });
  const face = page.getByLabel('Font', { exact: true });
  const margin = page.getByLabel('Margins');
  await page.addInitScript(() => {
    const key = 'sinopia:preferences:v1:global';
    if (!localStorage.getItem(key)) {
      localStorage.setItem(key, JSON.stringify({ size: 20, spacing: '0.39', theme: 'light' }));
    }
  });
  await page.goto('/');
  await expect(content).not.toBeEmpty();
  const anchor = Buffer.byteLength(await content.textContent());
  await page.getByRole('button', { name: 'Next page' }).click();
  await expect(page.locator('#number')).toHaveText(/^Page 2\b/);
  const original = await frame(canvas);

  await settings.focus();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Tab');
  await expect(face).toBeFocused();
  await expect(face).toHaveValue('serif');
  await expect(margin).toHaveValue('2');
  await expect(page.locator('#size')).toHaveText('20');
  await face.pressSequentially('Liberation Sans');
  await expect(face).toHaveValue('sans');
  await expect(content).not.toBeEmpty();
  const sans = await frame(canvas);
  expect(sans).not.toBe(original);
  await margin.press('w');
  await expect(margin).toHaveValue('48');
  await page.keyboard.press('Escape');
  await expect(settings).toBeFocused();
  await expect(content).not.toBeEmpty();
  const wide = await frame(canvas);
  expect(wide).not.toBe(sans);
  const passage = await content.textContent();
  const text = readFileSync(new URL('../../../examples/the-tide-clock.txt', import.meta.url), 'utf8');
  const body = Buffer.from(text.split(/\r?\n/).slice(1).join('\n').trimStart());
  const start = body.indexOf(passage);
  expect(start).toBeGreaterThanOrEqual(0);
  expect(start).toBeLessThanOrEqual(anchor);
  expect(start + Buffer.byteLength(passage)).toBeGreaterThan(anchor);
  await page.reload();
  await expect(content).toHaveText(passage);
  expect(await frame(canvas)).toBe(wide);
  await settings.click();
  await expect(face).toHaveValue('sans');
  await expect(margin).toHaveValue('48');
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
});

test('downloads only the requested EPUB position after reflow and interior restore', async ({ page }) => {
  const id = '9ad7e5a436520384';
  const key = 'sinopia:progress:' + id;
  const settings = page.getByRole('button', { name: 'Reading settings' });
  const action = page.getByRole('button', { name: 'Download reading position' });
  const content = page.locator('#content');
  const downloads = [];
  page.on('download', file => downloads.push(file));
  await page.addInitScript(key => {
    window.progressWrites = [];
    const save = Storage.prototype.setItem;
    Storage.prototype.setItem = function (name, value) {
      if (name === key) window.progressWrites.push(value);
      return save.call(this, name, value);
    };
  }, key);

  async function download(expected) {
    const before = await page.evaluate(() => window.progressWrites);
    const passage = await content.textContent();
    await settings.click();
    await expect(action).toBeEnabled();
    await action.focus();
    const [file] = await Promise.all([page.waitForEvent('download'), page.keyboard.press('Enter')]);
    expect(file.suggestedFilename()).toBe(id + '.position');
    expect(readFileSync(await file.path())).toEqual(Buffer.from(expected));
    await page.keyboard.press('Escape');
    expect(await page.evaluate(() => window.progressWrites)).toEqual(before);
    expect(await content.textContent()).toBe(passage);
  }

  await page.goto('/');
  await expect(content).not.toBeEmpty();
  await settings.click();
  await expect(action).toBeHidden();
  await page.keyboard.press('Escape');
  await upload(page, 'renamed.epub');
  await expectPosition(page, 1, 1);
  await page.getByRole('combobox', { name: 'Go to chapter' }).selectOption({ label: 'The Green Buoy' });
  await expectPosition(page, 2, 1);
  const anchor = Buffer.byteLength(await content.textContent());
  await page.getByRole('button', { name: 'Next page' }).click();
  await expectPosition(page, 2, 2);
  await enlarge(page);
  const face = page.getByLabel('Font', { exact: true });
  const margin = page.getByLabel('Margins');
  await settings.click();
  await page.getByLabel('Use separate settings for this book').check();
  await face.selectOption('sans');
  await margin.selectOption('24');
  await page.getByLabel('Line spacing').selectOption('0.64');
  const advanced = page.getByText('Advanced layout', { exact: true });
  const justify = page.getByLabel('Justify paragraphs');
  await advanced.press('Enter');
  await justify.press('Space');
  await expect(justify).toBeChecked();
  const panel = page.locator('#settings');
  expect(await panel.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.keyboard.press('Escape');
  await expect(content).not.toBeEmpty();
  expect(await page.evaluate(() => window.progressWrites)).toEqual(['2:1:0', '2:1:' + anchor]);
  expect(downloads).toHaveLength(0);
  // A changed store must not override the passage currently on screen.
  await page.evaluate(key => localStorage.setItem(key, '2:1:19'), key);
  await download('2:1:' + anchor);

  await page.reload();
  await expect(content).not.toBeEmpty();
  await settings.click();
  await expect(face).toHaveValue('serif');
  await expect(margin).toHaveValue('2');
  await page.keyboard.press('Escape');
  await upload(page, 'another-name.epub');
  await expectPosition(page, 2, 1);
  await settings.click();
  await expect(face).toHaveValue('sans');
  await expect(margin).toHaveValue('24');
  await expect(page.getByLabel('Line spacing')).toHaveValue('0.64');
  await advanced.press('Enter');
  await expect(justify).toBeChecked();
  await page.getByRole('button', { name: 'Use my defaults' }).click();
  await expect(justify).not.toBeChecked();
  await expect(face).toHaveValue('serif');
  await expect(margin).toHaveValue('2');
  await page.keyboard.press('Escape');
  await enlarge(page);
  await expect(content).toContainText('Dad');
  expect(downloads).toHaveLength(1);
  await download('2:1:19');
  expect(downloads).toHaveLength(2);
  expect(await page.evaluate(() => window.progressWrites)).toEqual([]);
});

test('reopens a saved book with its own settings and one turn after visiting both tools', async ({ page }) => {
  const button = name => page.getByRole('button', { name, exact: true });
  const content = page.locator('#content');
  await page.goto('/');
  await expect(content).not.toBeEmpty();
  const initialSize = await page.locator('#size').textContent();
  await upload(page, 'shelf.epub');
  await expectPosition(page, 1, 1);
  await page.getByRole('combobox', { name: 'Go to chapter' }).selectOption({ label: 'The Green Buoy' });
  await expectPosition(page, 2, 1);
  await button('Next page').click();
  await expectPosition(page, 2, 2);
  await button('Reading settings').click();
  await page.getByLabel('Use separate settings for this book').check();
  await button('Larger text').click();
  await page.getByLabel('Font', { exact: true }).selectOption('sans');
  await page.getByLabel('Margins').selectOption('48');
  await page.getByLabel('Line spacing').selectOption('0.18');
  await page.keyboard.press('Escape');
  await expect(content).not.toBeEmpty();
  const passage = await content.textContent();
  const enlarged = await frame(page.locator('canvas'));
  await page.keyboard.press('d');
  const dialog = page.getByRole('dialog');
  const word = dialog.getByRole('combobox');
  const term = await word.inputValue();
  expect(term).toBeTruthy();
  const data = Buffer.from('A local definition.');
  const index = Buffer.concat([Buffer.from(term), Buffer.alloc(9)]);
  index.writeUInt32BE(data.length, index.length - 4);
  const info = Buffer.from("StarDict's dict ifo file\nversion=2.4.2\nwordcount=1\nidxfilesize=" +
    index.length + "\nbookname=Small\nsametypesequence=m\n");
  await dialog.locator('#dictionary-panel input[type=file]').setInputFiles(
    [['ifo', info], ['idx', index], ['dict', data]].map(([ext, buffer]) =>
      ({ name: 'small.' + ext, mimeType: 'application/octet-stream', buffer })));
  await button('Look up').click();
  await expect(dialog).toContainText(data.toString());
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await button('Library').click();
  await button('Add current book').click();
  await expect(button('In library')).toBeVisible();
  await page.reload();
  await expect(content).not.toBeEmpty();
  await expect(page.locator('#size')).toHaveText(initialSize);
  await button('Library').click();
  await dialog.getByRole('button', { name: /^Open .*shelf\.epub/ }).click();
  await expect(dialog).toBeHidden();
  await expect(content).toHaveText(passage);
  await expect.poll(() => frame(page.locator('canvas'))).toBe(enlarged);
  await page.keyboard.press('s');
  await expect(dialog.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('1');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await button('Library').click();
  await dialog.getByRole('button', { name: /^Remove / }).click();
  await expect(dialog).toContainText('No saved books yet');
  await page.keyboard.press('Escape');
  await expect(content).toHaveText(passage);
});

test('startup preview and modal navigation never register a turn', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('#content')).not.toBeEmpty();
  await page.keyboard.press('s');
  const dialog = page.getByRole('dialog');
  await expect(dialog.locator('div:has(> dt:text-is("Sessions")) > dd')).toHaveText('0');
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(page.locator('#number')).toHaveText(/^Page 1\b/);
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('#number')).toHaveText(/^Page 2\b/);
  await page.keyboard.press('s');
  await expect(dialog.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('1');
});

test('statistics save on opening and show the current session and removed books across reload', async ({ page }) => {
  await page.addInitScript(() => {
    window.tick = 0;
    performance.now = () => window.tick;
    const noon = new Date(2026, 4, 15, 12).getTime();
    Date.now = () => noon + window.tick;
    window.writes = [];
    const write = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      window.writes.push(key);
      return write.call(this, key, value);
    };
  });
  const dialog = page.getByRole('dialog');
  const button = name => dialog.getByRole('button', { name, exact: true });
  const metric = label => dialog.locator(`div:has(> dt:text-is("${label}")) > dd`);
  const content = page.locator('#content');
  await page.goto('/');
  await expect(content).not.toBeEmpty();
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('#number')).toHaveText(/^Page 2\b/);
  await page.evaluate(() => window.tick += 2000);
  await upload(page, 'removed.epub');
  await expectPosition(page, 1, 1);
  await page.getByRole('combobox', { name: 'Go to chapter' }).selectOption({ label: 'The Green Buoy' });
  await expectPosition(page, 2, 1);
  await page.keyboard.press('l');
  await button('Add current book').click();
  await dialog.getByRole('button', { name: /^Remove / }).click();
  await expect(dialog).toContainText('No saved books yet');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await page.getByRole('button', { name: 'Next page' }).click();
  await expectPosition(page, 2, 2);
  const passage = await content.textContent();
  const pixels = await frame(page.locator('canvas'));
  await page.evaluate(() => { window.tick += 6000; window.writes = []; });
  await page.keyboard.press('s');
  await expect(button('This book')).toHaveAttribute('aria-pressed', 'true');
  await expect(metric('Average session')).toHaveText('6s');
  await button('Session').press('Space');
  await expect(metric('Page turns')).toHaveText('1');
  await expect(metric('Active time')).toHaveText('6s');
  await page.evaluate(() => window.tick += 60000);
  await button('All books').press('Enter');
  await expect(button('All books')).toHaveAttribute('aria-pressed', 'true');
  await expect(metric('Books')).toHaveText('2');
  await expect(metric('Sessions')).toHaveText('2');
  await expect(metric('Page turns')).toHaveText('2');
  await expect(metric('Average session')).toHaveText('4s');
  await expect(metric('Today')).toHaveText('8s');
  await expect(dialog.getByRole('listitem')).toHaveCount(7);
  await expect(dialog).toContainText('64 sessions per book');
  expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  expect(await page.evaluate(() => window.writes)).toEqual([expect.stringMatching(/^sinopia:statistics:v1:/)]);
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(content).toHaveText(passage);
  expect(await frame(page.locator('canvas'))).toBe(pixels);
  await page.reload();
  await expect(content).not.toBeEmpty();
  await page.keyboard.press('s');
  await button('Session').click();
  await expect(metric('Page turns')).toHaveText('0');
  await button('All books').click();
  await expect(metric('Books')).toHaveText('2');
  await expect(metric('Page turns')).toHaveText('2');
  await expect(metric('Active time')).toHaveText('8s');
});

test('unavailable browser storage leaves reading and in-memory settings usable', async ({ page }) => {
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.addInitScript(() => {
    for (const name of ['localStorage', 'indexedDB']) {
      Object.defineProperty(window, name, {
        get() { throw new DOMException('Storage denied', 'SecurityError'); },
      });
    }
  });
  await page.goto('/');
  await expect(page.locator('#content')).not.toBeEmpty();
  await page.keyboard.press('l');
  const dialog = page.getByRole('dialog');
  await expect(dialog.getByRole('button', { name: 'Retry loading library' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  const initial = Number(await page.locator('#size').textContent());
  await enlarge(page);
  await expect(page.locator('#size')).toHaveText(String(initial + 1));
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('#number')).toHaveText(/^Page 2\b/);
  await page.keyboard.press('s');
  await expect(dialog).toContainText('only in memory');
  await dialog.getByRole('button', { name: 'All books' }).click();
  await expect(dialog).toContainText('Saved history is unavailable');
  await expect(dialog).toContainText('only in memory');
  await expect(dialog.getByRole('button', { name: 'Retry' })).toBeVisible();
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Reading settings' }).click();
  await page.getByLabel('Font', { exact: true }).selectOption('sans');
  await page.getByLabel('Margins').selectOption('48');
  await page.keyboard.press('Escape');
  await upload(page, 'offline.epub');
  await expectPosition(page, 1, 1);
  await page.getByRole('button', { name: 'Reading settings' }).click();
  await expect(page.getByLabel('Font', { exact: true })).toHaveValue('sans');
  await expect(page.getByLabel('Margins')).toHaveValue('48');
  expect(errors).toEqual([]);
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

test('late and mismatched saved files cannot replace the book behind the library', async ({ page }) => {
  const content = page.locator('#content');
  const library = page.getByRole('button', { name: 'Library', exact: true });
  const dialog = page.getByRole('dialog');
  const row = dialog.getByRole('button', { name: 'Open delayed.txt' });
  await page.goto('/');
  await page.locator('#file').setInputFiles({
    name: 'delayed.txt', mimeType: 'text/plain', buffer: Buffer.from('Saved book.'),
  });
  await expect(content).toHaveText('Saved book.');
  await library.click();
  await dialog.getByRole('button', { name: 'Add current book' }).click();
  await expect(row).toBeVisible();
  await page.reload();
  await expect(content).not.toBeEmpty();
  const original = await content.textContent();
  await page.evaluate(() => {
    const read = File.prototype.arrayBuffer;
    let attempts = 0;
    File.prototype.arrayBuffer = async function () {
      const bytes = await read.call(this);
      if (this.name !== 'delayed.txt') return bytes;
      if (++attempts === 1) await new Promise(resolve => { window.releaseFile = resolve; });
      if (attempts === 2) return new TextEncoder().encode('Wrong book.').buffer;
      return bytes;
    };
  });
  await library.click();
  await row.click();
  await page.waitForFunction(() => !!window.releaseFile);
  await page.keyboard.press('Escape');
  await expect(library).toBeFocused();
  await library.click();
  await expect(row).toBeEnabled();
  await page.evaluate(() => window.releaseFile());
  await row.press('Enter');
  await expect(dialog).toContainText('Could not open this saved book');
  await expect(row).toBeFocused();
  expect(await content.textContent()).toBe(original);
  await row.press('Enter');
  await expect(library).toBeFocused();
  await expect(content).toHaveText('Saved book.');
});

test('library search and reversible marks survive restart and renamed re-add without reader writes', async ({ page }) => {
  const dialog = page.getByRole('dialog');
  const library = page.getByRole('button', { name: 'Library', exact: true });
  const search = dialog.getByRole('searchbox', { name: 'Search saved books' });
  const filter = dialog.getByRole('combobox', { name: 'Filter' });
  const sort = dialog.getByRole('combobox', { name: 'Sort by' });
  const rows = dialog.getByRole('button', { name: /^Open / });
  const favourite = dialog.getByRole('button', { name: /^Favourite The Tide Clock/ });
  const finished = dialog.getByRole('button', { name: /^Finished The Tide Clock/ });
  const content = page.locator('#content');
  const close = async () => {
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
  };
  const save = async () => {
    await library.click();
    await dialog.getByRole('button', { name: 'Add current book' }).click();
    await expect(dialog.getByRole('button', { name: 'In library' })).toBeVisible();
  };
  await page.goto('/');
  await expect(content).not.toBeEmpty();
  await upload(page, 'alpha.epub');
  await expectPosition(page, 1, 1);
  await page.getByRole('combobox', { name: 'Go to chapter' }).selectOption({ label: 'The Green Buoy' });
  await expectPosition(page, 2, 1);
  await page.getByRole('button', { name: 'Next page' }).click();
  await expectPosition(page, 2, 2);
  await enlarge(page);
  await expect(content).not.toBeEmpty();
  const passage = await content.textContent();
  const pixels = await frame(page.locator('canvas'));
  await save();
  const state = () => page.evaluate(() => Object.fromEntries(Object.entries(localStorage)
    .filter(([key]) => /^sinopia:(progress|preferences|statistics):/.test(key))));
  const before = await state();
  await search.fill('SINOPIA alpha tide');
  await expect(rows).toHaveCount(1);
  await rows.first().focus();
  await page.keyboard.press('ArrowRight');
  await expect(favourite).toBeFocused();
  await page.keyboard.press('Space');
  await expect(favourite).toHaveAttribute('aria-pressed', 'true');
  await expect(favourite).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(finished).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(finished).toHaveAttribute('aria-pressed', 'true');
  await expect(favourite).toHaveAttribute('aria-pressed', 'true');
  expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await filter.selectOption('unfinished');
  await expect(dialog).toContainText('No matching books');
  await search.fill('');
  await filter.selectOption('all');
  expect(await state()).toEqual(before);
  await close();
  await expect(content).toHaveText(passage);

  await page.locator('#file').setInputFiles({
    name: 'zulu.txt', mimeType: 'text/plain', buffer: Buffer.from('A different book.'),
  });
  await expect(content).toHaveText('A different book.');
  await save();
  await expect(rows.first()).toHaveAccessibleName('Open zulu.txt');
  await sort.selectOption('name');
  await expect(rows.first()).toHaveAccessibleName(/alpha.epub/);
  await sort.selectOption('recent');
  await expect(rows.first()).toHaveAccessibleName('Open zulu.txt');
  await page.reload();
  await expect(content).not.toBeEmpty();
  await library.click();
  await filter.selectOption('favourite');
  await expect(rows).toHaveCount(1);
  await expect(finished).toHaveAttribute('aria-pressed', 'true');
  await filter.selectOption('finished');
  await rows.first().click();
  await expect(dialog).toBeHidden();
  await expect(content).toHaveText(passage);
  expect(await frame(page.locator('canvas'))).toBe(pixels);
  await library.click();
  await dialog.getByRole('button', { name: /^Remove .*alpha.epub/ }).click();
  await expect(dialog).toContainText('Book removed');
  await close();
  await page.reload();
  await expect(content).not.toBeEmpty();
  await upload(page, 'renamed.epub');
  await expect(content).toHaveText(passage);
  await save();
  await expect(rows.first()).toHaveAccessibleName(/renamed.epub/);
  await expect(favourite).toHaveAttribute('aria-pressed', 'true');
  await expect(finished).toHaveAttribute('aria-pressed', 'true');
  await favourite.click();
  await expect(favourite).toHaveAttribute('aria-pressed', 'false');
  await expect(finished).toHaveAttribute('aria-pressed', 'true');
  await filter.selectOption('finished');
  await finished.click();
  await expect(dialog).toContainText('No matching books');
  await filter.selectOption('all');
  await expect(finished).toHaveAttribute('aria-pressed', 'false');
  await close();
  await page.keyboard.press('s');
  await expect(dialog.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('1');
});

test('legacy IndexedDB books remain searchable and a failed mark can be retried', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('#content')).not.toBeEmpty();
  await page.evaluate(async bytes => {
    // The original v1 store combined the title and author in one field.
    await new Promise((resolve, reject) => {
      const open = indexedDB.open('sinopia:books', 1);
      open.onupgradeneeded = () => {
        open.result.createObjectStore('catalog');
        open.result.createObjectStore('files');
      };
      open.onerror = () => reject(open.error);
      open.onsuccess = () => {
        const db = open.result;
        const tx = db.transaction(['catalog', 'files'], 'readwrite');
        const id = '9ad7e5a436520384';
        const name = 'legacy.epub';
        const file = new File([new Uint8Array(bytes)], name);
        tx.objectStore('catalog').put([{ id, name, title: 'The Tide Clock — Sinopia', size: file.size }], 'recent');
        tx.objectStore('files').put(file, id);
        tx.oncomplete = () => { db.close(); resolve(); };
        tx.onabort = () => reject(tx.error);
      };
    });
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (value, key) {
      const request = put.call(this, value, key);
      if (this.name === 'catalog' && key.startsWith('marks:')) {
        IDBObjectStore.prototype.put = put;
        this.transaction.abort();
      }
      return request;
    };
  }, [...epub]);
  await page.keyboard.press('l');
  const dialog = page.getByRole('dialog');
  await dialog.getByRole('searchbox').fill('SINOPIA legacy');
  const favourite = dialog.getByRole('button', { name: /^Favourite / });
  await expect(favourite).toHaveAttribute('aria-pressed', 'false');
  await favourite.click();
  await expect(dialog.getByRole('status')).toContainText('Could not update');
  await expect(favourite).toHaveAttribute('aria-pressed', 'false');
  await expect(favourite).toBeFocused();
  await favourite.click();
  await expect(favourite).toHaveAttribute('aria-pressed', 'true');
  await expect(dialog).not.toContainText('Could not update');
  await dialog.getByRole('button', { name: /^Open / }).click();
  await expect(dialog).toBeHidden();
  await expectPosition(page, 1, 1);
});

test('advanced layout reflows plain text and carries the same defaults into an EPUB', async ({ page }) => {
  const content = page.locator('#content');
  const canvas = page.locator('canvas');
  const controls = page.getByRole('button', { name: 'Reading settings' });
  const advanced = page.getByText('Advanced layout', { exact: true });
  const choices = [
    ['Left margin', '24'], ['Right margin', '48'], ['Top margin', '2'], ['Bottom margin', '24'],
    ['First-line indent', '48'], ['Paragraph gap', '12'],
  ];
  const flags = ['Bold text', 'Hyphenate words', 'Justify paragraphs'];
  await page.goto('/');
  await expect(content).not.toBeEmpty();
  const before = await frame(canvas);
  await controls.click();
  await advanced.click();
  for (const [name, value] of choices) {
    await page.getByRole('combobox', { name, exact: true }).selectOption(value);
  }
  for (const name of flags) await page.getByLabel(name).check();
  await page.keyboard.press('Escape');
  const after = await frame(canvas);
  expect(after).not.toBe(before);
  await page.reload();
  await expect(content).not.toBeEmpty();
  expect(await frame(canvas)).toBe(after);

  const key = 'sinopia:progress:9ad7e5a436520384';
  await page.evaluate(key => localStorage.setItem(key, '2:1:439'), key);
  await page.goto('/?sample=epub');
  await expect(content).toContainText('need');
  await controls.click();
  await advanced.click();
  for (const [name, value] of choices) {
    await expect(page.getByRole('combobox', { name, exact: true })).toHaveValue(value);
  }
  for (const name of flags) await expect(page.getByLabel(name)).toBeChecked();
  await page.getByLabel('Bold text').uncheck();
  const [file] = await Promise.all([
    page.waitForEvent('download'),
    page.getByRole('button', { name: 'Download reading position' }).click(),
  ]);
  expect(readFileSync(await file.path(), 'utf8')).toBe('2:1:439');
});
