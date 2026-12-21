// Use the Web suite's pinned Playwright without a second installation.
import { createRequire } from 'node:module';
const require = createRequire(new URL('../../platforms/web/e2e/package.json', import.meta.url));
const { chromium, expect } = require('@playwright/test');
const origin = process.argv[2];
if (!/^http:\/\/127\.0\.0\.1:\d+$/.test(origin)) throw Error('Expected the loopback test shelf');
const browser = await chromium.launch();
try {
  for (const width of [390, 1100]) {
    const page = await browser.newPage({ viewport: { width, height: 440 } });
    const button = name => page.getByRole('button', { name, exact: true });
    const content = page.locator('#content');
    const requests = [];
    page.on('request', request => {
      const url = new URL(request.url());
      if (url.pathname === '/shelf.json' || url.pathname.startsWith('/books/')) {
        requests.push(url.pathname);
      }
    });
    await page.goto(origin);
    await expect(content).not.toBeEmpty();
    await button('Library').click();
    expect(requests).toEqual([]);
    await button('Shared shelf').click();
    await page.getByRole('button', { name: /^Open the-tide-clock/ }).click();
    await expect(content).toContainText('The Harbour Bell');
    expect(requests).toEqual(['/shelf.json', '/books/0001.epub']);
    await page.getByRole('combobox', { name: 'Go to chapter' }).selectOption({ label: 'The Green Buoy' });
    await button('Next page').click();
    await expect(page.locator('#number')).toHaveText(/^Ch\. 2 · Page 2\b/);
    const passage = await content.textContent();
    await button('Library').click();
    await button('Add current book').click();
    await expect(button('In library')).toBeVisible();
    await page.reload();
    await expect(content).not.toBeEmpty();
    await page.context().setOffline(true);
    await button('Library').click();
    await page.getByRole('dialog').getByRole('button', { name: /^Open / }).click();
    await expect(content).toHaveText(passage);
    expect(requests).toHaveLength(2);
    await page.close();
    console.log('Shared book saved and reopened offline at width', width);
  }
} finally {
  await browser.close();
}
