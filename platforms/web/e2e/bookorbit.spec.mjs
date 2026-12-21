import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { expect, test } from '@playwright/test';

const epub = readFileSync(new URL('../../../examples/the-tide-clock.epub', import.meta.url));
const root = '/api/v1/opds';
const first = root + '/catalog?page=1&size=1';
const second = root + '/catalog?page=2&size=1';
const download = root + '/8/download?fileId=3&variant=original';
const feed = body => ({
  contentType: 'application/atom+xml; charset=utf-8',
  body: '<feed xmlns="http://www.w3.org/2005/Atom">' + body + '</feed>',
});
const section = '<entry><title>All Books</title><link rel="subsection" type="application/atom+xml;profile=opds-catalog;kind=acquisition" href="/api/v1/opds/catalog?page=1&amp;size=1"/></entry>';
const entry = '<entry><title>The Tide &amp; Clock</title><author><name>Test Author</name></author><link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/api/v1/opds/8/download?fileId=3&amp;variant=original"/></entry>';

function controls(page) {
  const dialog = page.getByRole('dialog');
  const button = name => dialog.getByRole('button', { name });
  const content = page.locator('#content');
  async function enter() {
    await expect(content).not.toBeEmpty();
    await page.keyboard.press('l');
    await button('BookOrbit').press('Enter');
    await expect(dialog).toHaveAccessibleName('BookOrbit');
    await expect(button('Browse catalog')).toBeFocused();
  }
  return { dialog, button, content, enter };
}

test('trusted HTTPS catalog signs in only on request, navigates and imports a real offline EPUB', async ({ page }) => {
  const { dialog, button, content, enter } = controls(page);
  const origin = 'https://books.invalid';
  const basic = password => 'Basic ' + Buffer.from('fixture:' + password).toString('base64');
  const requests = [];
  const pages = new Map([
    [root, feed('<title>BookOrbit</title>' + section)],
    [first, feed('<title>First Page</title><link rel="next" href="?page=2&amp;size=1"/>')],
    [second, feed('<link rel="previous" href="?page=1&amp;size=1"/>' + entry.replace('/api/v1/opds/', ''))],
    [download, { contentType: 'application/epub+zip', body: epub,
      headers: { 'Content-Disposition': 'attachment; filename="../../untrusted.epub"' } }],
  ]);
  // Intercept every request, even the app itself, so no DNS, TLS server or
  // external service is needed. All account inputs below are fixtures.
  await page.route('**/*', async route => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.origin === origin && /^\/[\w.-]*$/.test(url.pathname) && !url.pathname.includes('..')) {
      const file = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
      return route.fulfill({ path: fileURLToPath(new URL('../../../target/web/' + file, import.meta.url)) });
    }
    const headers = await req.allHeaders();
    requests.push({ url: req.url(), headers });
    if (url.origin !== origin || !pages.has(url.pathname + url.search)) return route.abort();
    if (headers.authorization !== basic('disposable')) {
      return route.fulfill({ status: 401, body: 'untrusted detail' });
    }
    return route.fulfill(pages.get(url.pathname + url.search));
  });
  await page.goto(origin + '/?fixture=private');
  await page.evaluate(() => { document.cookie = 'fixture=private'; });
  await enter();
  await expect(dialog).toContainText(origin + root);
  await expect(dialog).not.toContainText('private');
  expect(requests).toEqual([]);
  const before = await content.textContent();
  await page.keyboard.press('Space');
  const username = dialog.getByLabel('OPDS username');
  const password = dialog.getByLabel('OPDS password');
  await expect(username).toBeFocused();
  await expect(dialog).not.toContainText('untrusted detail');
  await username.fill('fixture');
  await password.fill('rejected');
  await button('Sign in').click();
  await expect(dialog).toContainText('Sign-in failed.');
  await expect(username).toBeFocused();
  await expect(password).toHaveValue('');
  await username.fill('fixture');
  await password.fill('disposable');
  await password.press('Enter');
  await expect(button('All Books')).toBeFocused();
  await expect(password).toHaveValue('');
  await expect(username).toHaveValue('');
  await page.keyboard.press('Enter');
  await button('Next page').click();
  await button('Previous page').click();
  await button('Next page').click();
  await expect(button('Previous page')).toBeFocused();
  await page.keyboard.press('ArrowDown');
  const acquire = button(/^Import The Tide & Clock.*Test Author/);
  await expect(acquire).toBeFocused();
  expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.keyboard.press('Enter');
  await expect(dialog).toContainText('Book imported.');
  await expect(content).toHaveText(before);
  await expect(button('Shared shelf')).toHaveCount(0);
  const saved = button(/^Open The Tide Clock.*[0-9a-f]{16}\.epub/);
  await expect(saved).toBeFocused();
  await expect(dialog).not.toContainText('untrusted.epub');
  await button('BookOrbit').click();
  await button('Browse catalog').click();
  await expect(username).toBeFocused();
  await button('Back to library').click();
  const paths = [root, root, root, first, second, first, second, download, root];
  expect(requests.map(r => r.url)).toEqual(paths.map(path => origin + path));
  expect(requests.map(r => r.headers.authorization)).toEqual([
    undefined, basic('rejected'), ...Array(6).fill(basic('disposable')), undefined,
  ]);
  for (const { headers } of requests) {
    expect(headers.cookie).toBeUndefined();
    expect(headers.referer).toBeUndefined();
  }
  await saved.click();
  await expect(content).toContainText('The Harbour Bell');
  await page.getByRole('button', { name: 'Next page' }).click();
  await expect(page.locator('#number')).toHaveText(/^Ch\. 1 · Page 2\b/);
  const passage = await content.textContent();
  await page.reload();
  await expect(content).not.toBeEmpty();
  await page.keyboard.press('l');
  await saved.click();
  await expect(content).toHaveText(passage);
  await page.keyboard.press('s');
  await expect(dialog.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('1');
  expect(requests).toHaveLength(paths.length);
  expect(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]))).not.toMatch(/disposable|books\.invalid|fixture/);
});

test('blocked redirects, malformed feeds, unsafe links, failed saves and cancellation leave reading intact', async ({ page }) => {
  const { dialog, button, enter, content } = controls(page);
  const unsafe = ['https://elsewhere.invalid/api/v1/opds/catalog', '/shelf.json', '/api/v1/opds/catalog?token=private',
    '/api/v1/opds/../opds/catalog', '/api/v1/opds/8/download?fileId=1'];
  const badLinks = unsafe.map(path => section.replace('All Books', 'Unsafe')
    .replace('/api/v1/opds/catalog?page=1&amp;size=1', path)).join('');
  const responses = [
    { status: 302, headers: { Location: '/forbidden' } },
    { contentType: 'application/xml', body: '<!DOCTYPE feed>' + feed(section).body },
    feed('<entry xml:base="https://elsewhere.invalid/"/>'),
    feed(section.repeat(257)),
    feed('x'.repeat(512 * 1024)),
  ];
  const rejected = responses.length;
  responses.push(feed(badLinks + entry.replace('The Tide &amp; Clock', '&lt;img src=x&gt;')));
  let redirected = false;
  await page.route('**/forbidden', route => { redirected = true; return route.abort(); });
  await page.route('**/api/v1/opds', route => route.fulfill(responses.shift()));
  let resolvePending;
  const pending = new Promise(resolve => { resolvePending = resolve; });
  let attempt = 0;
  await page.route('**/api/v1/opds/8/download*', async route => {
    if (++attempt === 1) await pending;
    return route.fulfill({ contentType: 'application/epub+zip', body: attempt === 2 ? 'broken' : epub });
  });
  await page.goto('/');
  await enter();
  const passage = await content.textContent();
  await button('Browse catalog').click();
  for (let i = 0; i < rejected; i++) {
    await expect(dialog).toContainText('BookOrbit unavailable');
    await button('Retry').click();
  }
  const list = dialog.getByRole('list', { name: 'BookOrbit catalog' });
  await expect(list.getByRole('button')).toHaveCount(1);
  await expect(list.locator('img')).toHaveCount(0);
  await expect(dialog).not.toContainText('private');
  expect(redirected).toBe(false);
  await button(/^Import <img/).click();
  await expect.poll(() => attempt).toBe(1);
  await button('Cancel').click();
  resolvePending();
  await expect(dialog).toContainText('Cancelled.');
  await button('Retry').click();
  await expect(dialog).toContainText('Could not import');
  await page.evaluate(() => Object.defineProperty(window, 'indexedDB', { value: undefined, configurable: true }));
  await button('Retry').click();
  await expect.poll(() => attempt).toBe(3);
  await expect(dialog).toContainText('Could not import');
  await page.evaluate(() => { delete window.indexedDB; });
  await button('Back to library').click();
  await page.keyboard.press('Escape');
  await expect(content).toHaveText(passage);
  await page.reload();
  await expect(content).not.toBeEmpty();
  await page.keyboard.press('l');
  await expect(dialog).toContainText('No saved books yet');
});
