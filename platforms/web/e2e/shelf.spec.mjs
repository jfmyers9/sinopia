import { readFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';

const epub = readFileSync(new URL('../../../examples/the-tide-clock.epub', import.meta.url));
const book = { title: 'The Tide Clock', path: '/books/0001.epub', bytes: epub.length };
const catalog = { version: 1, books: [book] };

function controls(page) {
  const button = name => page.getByRole('button', { name, exact: true });
  const dialog = page.getByRole('dialog');
  const content = page.locator('#content');
  const open = button('Open The Tide Clock');
  async function library() {
    await page.keyboard.press('l');
    await expect(dialog).toHaveAccessibleName('Library');
  }
  async function shared() {
    await library();
    await button('Shared shelf').press('Enter');
    await expect(dialog).toHaveAccessibleName('Shared shelf');
  }
  async function turns(n) {
    await page.keyboard.press('s');
    await expect(dialog.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText(String(n));
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
  }
  return { button, dialog, content, open, library, shared, turns };
}

test('only explicit choices fetch a catalog and one EPUB, saved copies resume without the shelf', async ({ page }) => {
  const { button, dialog, content, open, library, shared, turns } = controls(page);
  const requests = [];
  const title = '<img src=x> ' + 'Å'.repeat(92);
  let offline = false;
  await page.route('**/shelf.json*', async route => {
    requests.push(route.request());
    if (offline) return route.abort('internetdisconnected');
    return route.fulfill({ json: { version: 1, books: [book, { ...book, title, path: '/books/0002.epub' }] } });
  });
  await page.route('**/books/**', route => {
    requests.push(route.request());
    return route.fulfill({ body: epub, contentType: 'application/epub+zip' });
  });
  await page.goto('/?placeholder=private');
  await expect(content).not.toBeEmpty();
  await page.evaluate(() => { document.cookie = 'fixture=not-for-shelf; path=/'; });
  await library();
  await expect(dialog).toContainText('No saved books yet');
  expect(requests).toHaveLength(0);
  await button('Shared shelf').press('Space');
  const list = dialog.getByRole('list', { name: 'Shared books' });
  await expect(list.getByRole('button')).toHaveCount(2);
  await expect(list.locator('img')).toHaveCount(0);
  await expect(open).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(button('Open ' + title)).toBeFocused();
  expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.keyboard.press('Home');
  await expect(open).toBeFocused();
  expect(requests).toHaveLength(1);
  await page.keyboard.press('Enter');
  await expect(dialog).toBeHidden();
  await expect(content).toContainText('The Harbour Bell');
  expect(requests.map(req => req.url())).toEqual([new URL('/shelf.json', page.url()).href, new URL(book.path, page.url()).href]);
  for (const req of requests) {
    const headers = await req.allHeaders();
    expect(req.method()).toBe('GET');
    for (const name of ['authorization', 'cookie', 'referer']) expect(headers[name]).toBeUndefined();
  }
  await turns(0);
  await page.getByRole('combobox', { name: 'Go to chapter' }).selectOption({ label: 'The Green Buoy' });
  await button('Next page').click();
  await expect(page.locator('#number')).toHaveText(/^Ch\. 2 · Page 2\b/);
  const passage = await content.textContent();
  await library();
  await expect(dialog).toContainText('No saved books yet');
  await button('Add current book').click();
  await expect(button('In library')).toBeVisible();
  await page.reload();
  await expect(content).not.toBeEmpty();
  await shared();
  await open.click();
  await expect(dialog).toBeHidden();
  await expect(content).toHaveText(passage);
  await turns(1);
  offline = true;
  await page.reload();
  await expect(content).not.toBeEmpty();
  await shared();
  await expect(dialog).toContainText('Shared shelf unavailable');
  await button('Back to library').click();
  await expect(button('Shared shelf')).toBeFocused();
  await dialog.getByRole('button', { name: /^Open .*0001\.epub/ }).click();
  await expect(dialog).toBeHidden();
  await expect(content).toHaveText(passage);
  await turns(1);
  expect(requests).toHaveLength(5);
});

test('catalog errors and damaged EPUBs allow retry without disclosing the URL or losing the page', async ({ page }) => {
  const { button, dialog, content, open, shared, turns } = controls(page);
  let attempt = 0, followed = false, damaged = true;
  await page.route('**/forbidden*', route => {
    followed = true;
    return route.fulfill({ json: catalog });
  });
  await page.route('**/shelf.json', route => {
    if (++attempt === 1) return route.fulfill({ status: 302, headers: { Location: '/forbidden?placeholder=private' } });
    if (attempt === 2) return route.fulfill({ json: { version: 1, books: [{ ...book, path: '/forbidden' }] } });
    return route.fulfill({ json: catalog });
  });
  await page.route('**/books/0001.epub', route => route.fulfill({ body: damaged ? Buffer.alloc(epub.length) : epub }));
  await page.goto('/');
  await expect(content).not.toBeEmpty();
  const previous = await content.textContent();
  await shared();
  await expect(button('Retry')).toBeFocused();
  await expect(dialog).not.toContainText('private');
  await button('Retry').press('Enter');
  await expect(dialog).toContainText('Shared shelf unavailable');
  await button('Retry').click();
  await open.click();
  await expect(dialog).toContainText('Could not open this shared EPUB');
  await expect(content).toHaveText(previous);
  expect(followed).toBe(false);
  damaged = false;
  await button('Retry').press('Space');
  await expect(dialog).toBeHidden();
  await expect(content).toContainText('The Harbour Bell');
  await turns(0);
});

test('cancel and Escape abort pending shared reads and ignore late results on reopen', async ({ page }) => {
  const { button, dialog, content, open, shared, library, turns } = controls(page);
  let catalogRequest, bookRequest;
  await page.route('**/shelf.json', route => {
    if (!catalogRequest) { catalogRequest = route; return; }
    return route.fulfill({ json: catalog });
  });
  await page.route('**/books/0001.epub', route => { bookRequest = route; });
  await page.goto('/');
  await expect(content).not.toBeEmpty();
  const previous = await content.textContent();
  await shared();
  await expect.poll(() => Boolean(catalogRequest)).toBe(true);
  const cancelled = page.waitForEvent('requestfailed', request => request.url().endsWith('/shelf.json'));
  await button('Cancel').press('Space');
  await cancelled;
  await expect(dialog).toContainText('Cancelled');
  await button('Retry').click();
  await open.click();
  await expect.poll(() => Boolean(bookRequest)).toBe(true);
  const aborted = page.waitForEvent('requestfailed', request => request.url().endsWith(book.path));
  await page.keyboard.press('Escape');
  await aborted;
  await expect(dialog).toBeHidden();
  await library();
  await catalogRequest.fulfill({ json: catalog });
  await bookRequest.fulfill({ body: epub });
  await expect(dialog).toContainText('No saved books yet');
  await expect(content).toHaveText(previous);
  await page.keyboard.press('Escape');
  await turns(0);
});
