import { readFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';
import { serveReader } from './reader-fixture.mjs';

const origin = 'https://books.invalid';
const documentID = 'cb7cb42d05988b4a87504f2163a6af36';
const push = '/api/v1/koreader/syncs/progress';
const pull = push + '/' + documentID;
const key = 'sinopia:progress:9ad7e5a436520384';
const epub = readFileSync(new URL('../../../examples/the-tide-clock.epub', import.meta.url));
const start = '/body[1]/DocFragment[2]/body[1]/h1[1]/text()[1].0';
const exact = { document: documentID, progress: '/body/DocFragment[2]/body/p[1]/em/text().0',
  percentage: 0.01, timestamp: 14 };
const otherPassage = '/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25';

async function fixture(page, record) {
  const peer = { record, calls: [], puts: [], user: 'progress-only' };
  await serveReader(page, origin, async (route, url, req) => {
    const headers = await req.allHeaders();
    peer.calls.push(req.method() + ' ' + url.pathname);
    expect(url.origin).toBe(origin);
    expect(url.search).toBe('');
    expect(headers.cookie).toBeUndefined();
    expect(headers.referer).toBeUndefined();
    expect(headers.authorization).toBeUndefined();
    expect(headers['x-auth-user']).toBe(peer.user);
    expect(headers['x-auth-key']).toBe('d513c70327c5e88a445a05cae1aed964');
    if (peer.intercept) return peer.intercept(route);
    if (req.method() === 'GET') {
      expect(url.pathname).toBe(pull);
      const entries = Object.entries(peer.record);
      if (peer.calls.length % 2 === 0) entries.reverse();
      return route.fulfill({ json: Object.fromEntries(entries) });
    }
    expect(req.method()).toBe('PUT');
    expect(url.pathname).toBe(push);
    const body = req.postDataJSON();
    peer.puts.push(body);
    if (!peer.ignorePush) peer.record = body;
    return route.fulfill({ json: { document: documentID, timestamp: 42 } });
  });
  const dialog = page.getByRole('dialog', { name: 'KOReader Sync' });
  const button = name => page.getByRole('button', { name, exact: true });
  const status = dialog.locator('#sync-status');
  const saved = () => page.evaluate(key => localStorage.getItem(key), key);
  async function open() {
    await page.locator('#file').setInputFiles({ name: 'fixture.epub', mimeType: 'application/epub+zip', buffer: epub });
    await expect(page.locator('#number')).toHaveText(/^Ch\. /);
  }
  async function settings(action = 'KOReader Sync') {
    await button('Reading settings').click();
    await button(action).click();
    await expect(dialog).toBeVisible();
  }
  async function signIn() {
    await settings();
    await dialog.getByLabel('Sync username').fill(peer.user);
    await page.keyboard.press('Enter');
    await expect(dialog.getByLabel('Sync password')).toBeFocused();
    await dialog.getByLabel('Sync password').fill('sync-password');
    await page.keyboard.press('Enter');
  }
  await page.goto(origin + '/?fixture=private');
  await expect(page.locator('#content')).not.toBeEmpty();
  await page.evaluate(() => { document.cookie = 'fixture=private'; });
  await open();
  expect(peer.calls).toEqual([]);
  return { peer, dialog, status, button, saved, open, settings, signIn };
}

test('keyboard password correction never submits until requested and resets on retry, sign-out and exit', async ({ page }) => {
  const { dialog, status, button, peer, settings } = await fixture(page, exact);
  const password = page.locator('#sync-password');
  const username = dialog.getByLabel('Sync username');
  async function expectReset() {
    await expect(password).toHaveAttribute('type', 'password');
    await expect(password).toHaveValue('');
    await expect(button('Show password')).toBeVisible();
  }
  await settings();
  await expect(dialog).toContainText('BookOrbit server');
  await expectReset();
  await username.fill(peer.user);
  await page.keyboard.press('Tab');
  await expect(password).toBeFocused();
  await password.fill('sync-passworx');
  await page.keyboard.press('Tab');
  await expect(button('Show password')).toBeFocused();
  await expect(button('Show password')).toHaveAttribute('aria-controls', 'sync-password');
  await page.keyboard.press('Enter');
  await expect(button('Hide password')).toBeFocused();
  await expect(password).toHaveAttribute('type', 'text');
  await page.keyboard.press('Shift+Tab');
  await expect(password).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('Backspace');
  await page.keyboard.type('d');
  await page.keyboard.press('Tab');
  await page.keyboard.press('Space');
  await expect(password).toHaveAttribute('type', 'password');
  await expect(password).toHaveValue('sync-password');
  await page.keyboard.press('Enter');
  await expect(password).toHaveAttribute('type', 'text');
  expect(peer.calls).toEqual([]);

  peer.intercept = route => route.fulfill({ status: 401 });
  await password.press('Enter');
  await expect(status).toContainText('sign-in rejected');
  await expectReset();
  peer.intercept = undefined;
  await username.fill(peer.user);
  await password.fill('sync-password');
  await button('Show password').press('Enter');
  await button('Sign in and compare').press('Enter');
  await expect(status).toContainText('positions differ');
  await expect(password).toHaveAttribute('type', 'password');
  await expect(password).toHaveValue('');
  await button('Sign out').press('Enter');
  await expectReset();

  await password.fill('disposable-correction');
  await button('Show password').press('Enter');
  await page.keyboard.press('Escape');
  await expect(button('Reading settings')).toBeFocused();
  await expect(password).toHaveAttribute('type', 'password');
  await expect(password).toHaveValue('');
  await settings();
  await expectReset();
  expect(peer.calls).toEqual(['GET ' + pull, 'GET ' + pull]);
  expect(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage])))
    .not.toMatch(/sync-passwor|disposable-correction|d513c70/);
});

test('review, exact restore, local undo and explicit publish use a separate tab-only account', async ({ page }) => {
  const { peer, dialog, status, button, saved, signIn, open, settings } = await fixture(page, exact);
  await signIn();
  await expect(status).toContainText('positions differ');
  await expect(dialog).toContainText('Chapter 1 · Byte 54');
  await expect(dialog).toContainText('sea went missing');
  await expect(dialog.getByLabel('Automatic sync')).not.toBeChecked();
  await expect(dialog.getByLabel('Sync password')).toHaveValue('');
  expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await button('Use remote').click();
  expect(await saved()).toBeNull();
  expect(peer.calls).toEqual(['GET ' + pull]);
  await button('Confirm local restore').click();
  await expect(status).toContainText('saved locally');
  expect(await saved()).toBe('2:0:54');
  await button('Undo local restore').click();
  await expect(status).toContainText('Restored');
  expect(await saved()).toBe('2:0:0');
  await button('Compare again').click();
  await button('Push local').click();
  await expect(status).toContainText('no remote undo');
  expect(peer.puts).toEqual([]);
  await button('Confirm push').click();
  await expect(status).toContainText('Push verified');
  expect(peer.calls).toEqual([...Array(4).fill('GET ' + pull), 'PUT ' + push, 'GET ' + pull]);
  expect(peer.puts).toEqual([{ document: documentID, percentage: 0, progress: start,
    timestamp: expect.any(Number), device: 'Sinopia Web', device_id: expect.any(String) }]);
  await button('Back to reading').click();
  await page.keyboard.press('s');
  await expect(page.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('0');
  await page.keyboard.press('Escape');
  await page.reload();
  await expect(page.locator('#content')).not.toBeEmpty();
  await open();
  await settings();
  await expect(dialog.getByLabel('Sync username')).toHaveValue('');
  expect(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage])))
    .not.toMatch(/progress-only|sync-password|d513c70|books\.invalid/);
  expect(peer.calls).toHaveLength(6);
});

test('library opens stay offline and returning to the current book keeps its live session', async ({ page }) => {
  const { peer, status, button, saved, signIn } = await fixture(page, exact);
  await signIn();
  await expect(status).toContainText('positions differ');
  await page.getByLabel('Automatic sync').check();
  await button('Back to reading').click();
  const library = button('Library');
  const shelf = page.getByRole('dialog', { name: 'Library' });
  const row = shelf.getByRole('button', { name: /^Open .*fixture\.epub/ });
  const content = page.locator('#content');
  await library.click();
  await button('Add current book').click();
  await expect(row).toBeVisible();
  await button('Close').click();
  await expect(library).toBeFocused();
  await page.locator('#file').setInputFiles({
    name: 'other.txt', mimeType: 'text/plain', buffer: Buffer.from('Another book.'),
  });
  await expect(content).toHaveText('Another book.');
  await library.click();
  await row.press('Enter');
  await expect(library).toBeFocused();
  await expect(content).toContainText('The Harbour Bell');
  await page.keyboard.press('PageDown');
  await expect(content).not.toContainText('The Harbour Bell');
  const passage = await content.textContent();
  const position = await saved();
  expect(position).toMatch(/^2:/);
  await page.keyboard.press('l');
  await expect(row).toHaveAttribute('aria-current', 'true');
  await row.press('Space');
  await expect(library).toBeFocused();
  expect(await content.textContent()).toBe(passage);
  expect(await saved()).toBe(position);
  await page.keyboard.press('s');
  await button('Session').click();
  await expect(page.locator('div:has(> dt:text-is("Page turns")) > dd')).toHaveText('1');
  expect(peer.calls).toEqual(['GET ' + pull]);
});

test('automated open and Finish reading require an unchanged exact baseline and real movement', async ({ page }) => {
  const { peer, dialog, status, button, saved, signIn, open, settings } = await fixture(page, exact);
  await signIn();
  await expect(status).toContainText('positions differ');
  await dialog.getByLabel('Automatic sync').check();
  await button('Back to reading').click();
  await open();
  await expect.poll(saved).toBe('2:0:54');
  await expect(dialog).toBeHidden();
  await settings('Finish reading and sync');
  await expect(status).toContainText('No new position');
  expect(peer.puts).toEqual([]);
  await button('Back to reading').click();
  await button('Next page').click();
  const local = await saved();
  expect(local).not.toBe('2:0:54');
  await settings('Finish reading and sync');
  await expect(status).toContainText('Push verified');
  expect(peer.puts).toHaveLength(1);
  expect(peer.puts[0].progress).toContain('/DocFragment[');
  expect(peer.puts[0].percentage).toBeGreaterThan(0.01);
  expect(await saved()).toBe(local);
  await button('Back to reading').click();
  await open();
  await expect.poll(() => peer.calls.length).toBe(9);
  await expect(dialog).toBeHidden();
  // Same login, same saved passage, a turn from another device.
  peer.record = { ...exact, progress: otherPassage, timestamp: 88 };
  await open();
  await expect.poll(saved).toBe('2:1:439');
  await expect(dialog).toBeHidden();
  await button('Previous page').click();
  peer.record = { ...peer.record, timestamp: peer.record.timestamp + 1 };
  await settings('Finish reading and sync');
  await expect(status).toContainText('Review the current positions');
  expect(peer.puts).toHaveLength(1);
  await button('Sign out').click();
  await expect(dialog.getByLabel('Sync username')).toBeVisible();
  await button('Back to reading').click();
  await open();
  await expect(dialog).toBeHidden();
  expect(peer.calls).toHaveLength(12);
});

test('stale records, estimates, cancellation and cross-tab changes never authorize a silent write', async ({ page }) => {
  const { peer, dialog, status, button, saved, signIn, open, settings } = await fixture(page, exact);
  await signIn();
  await button('Push local').click();
  peer.record = { ...exact, timestamp: 99 };
  await button('Confirm push').click();
  await expect(status).toContainText('changed');
  expect(peer.puts).toEqual([]);
  peer.record = { document: documentID, percentage: 0.6 };
  await button('Compare again').click();
  await expect(status).toContainText('estimate');
  await dialog.getByLabel('Automatic sync').check();
  await button('Back to reading').click();
  await open();
  await expect(status).toContainText('estimate');
  await expect(button('Push local')).toHaveCount(0);
  await expect(dialog.locator('#sync-passage')).not.toBeEmpty();
  expect(await saved()).toBeNull();
  await button('Use approximate position').click();
  await expect(status).toContainText('approximate passage');
  expect(await saved()).toBeNull();
  await button('Confirm local restore').click();
  await expect(status).toContainText('saved locally');
  expect(await saved()).toBe('2:1:514');
  await button('Undo local restore').click();
  await expect(status).toContainText('Restored');
  peer.record = exact;
  await button('Compare again').click();
  await button('Use remote').click();
  await page.evaluate(key => localStorage.setItem(key, '2:1:19'), key);
  await button('Confirm local restore').click();
  await expect(status).toContainText('changed');
  expect(await saved()).toBe('2:1:19');
  await page.evaluate(key => localStorage.setItem(key, '2:0:0'), key);
  let release;
  const paused = new Promise(resolve => { release = resolve; });
  peer.intercept = async route => { await paused; await route.fulfill({ json: exact }); };
  const before = peer.calls.length;
  await button('Compare again').click();
  await expect.poll(() => peer.calls.length).toBe(before + 1);
  await page.keyboard.press('Escape');
  release();
  await settings();
  await expect(button('Use remote')).toHaveCount(0);
  expect(await saved()).toBe('2:0:0');
  expect(peer.puts).toEqual([]);
});

test('a competing passage invalidates the restore even at the same timestamp and percentage', async ({ page }) => {
  const { peer, dialog, status, button, saved, signIn } = await fixture(page, exact);
  await page.keyboard.press('PageDown');
  const local = await saved();
  const content = page.locator('#content');
  const passage = await content.textContent();
  await signIn();
  await expect(dialog.locator('#sync-remote')).toContainText('Chapter 1 · Byte 54');
  await button('Use remote').press('Enter');
  peer.record = { ...exact, progress: otherPassage };
  await page.keyboard.press('Enter');
  await expect(status).toContainText('BookOrbit progress changed');
  await expect(dialog.locator('#sync-review')).toBeHidden();
  await expect(dialog.locator('#sync-passage')).toBeEmpty();
  await expect(button('Confirm local restore')).toHaveCount(0);
  await expect(button('Push local')).toHaveCount(0);
  expect(await saved()).toBe(local);
  expect(await content.textContent()).toBe(passage);
  await page.keyboard.press('Tab');
  await expect(button('Compare again')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(dialog.locator('#sync-remote')).toContainText('Chapter 2 · Byte 439');
  await expect(button('Confirm local restore')).toHaveCount(0);
  expect(await saved()).toBe(local);
  expect(peer.calls).toEqual(Array(3).fill('GET ' + pull));

  // A truncated verification response must also consume this new decision.
  await button('Use remote').click();
  peer.intercept = route => route.fulfill({ contentType: 'application/json',
    body: JSON.stringify(peer.record).slice(0, -1) });
  await button('Confirm local restore').click();
  await expect(status).toContainText('Could not recheck BookOrbit');
  await expect(button('Use remote')).toHaveCount(0);
  await expect(button('Undo local restore')).toHaveCount(0);
  expect(await saved()).toBe(local);
  await button('Back to reading').click();
  await expect(content).toHaveText(passage);
  await page.keyboard.press('PageUp');
  await expect(content).toContainText('The Harbour Bell');
  expect(peer.calls).toEqual(Array(4).fill('GET ' + pull));
});

test('a receipt without a matching read-back never counts as a successful finish', async ({ page }) => {
  const { peer, dialog, status, button, saved, signIn, settings, open } = await fixture(page, {});
  peer.ignorePush = true;
  await signIn();
  await expect(status).toContainText('send the current position');
  await dialog.getByLabel('Automatic sync').check();
  await button('Back to reading').click();
  await button('Next page').click();
  const local = await saved();
  await settings('Finish reading and sync');
  await expect(status).toContainText('Push outcome unknown');
  expect(peer.calls).toEqual(['GET ' + pull, 'GET ' + pull, 'GET ' + pull, 'PUT ' + push, 'GET ' + pull]);
  await button('Compare again').click();
  await expect(status).toContainText('send the current position');
  expect(await saved()).toBe(local);
  await button('Back to reading').click();
  peer.record = exact;
  await open();
  await expect(status).toContainText('positions differ');
  expect(await saved()).toBe(local);
  expect(peer.puts).toHaveLength(1);
});

test('cancelling a delayed restore recheck releases the reader before the reply arrives', async ({ page }) => {
  const { peer, dialog, status, button, saved, signIn, settings } = await fixture(page, exact);
  const content = page.locator('#content');
  await page.keyboard.press('PageDown');
  const passage = await content.textContent();
  const local = await saved();
  expect(local).toMatch(/^2:0:[1-9]/);
  await signIn();
  await button('Use remote').click();
  const reply = Promise.withResolvers();
  peer.intercept = async route => {
    await reply.promise;
    await route.fulfill({ json: exact });
  };
  try {
    await button('Confirm local restore').press('Enter');
    await expect.poll(() => peer.calls.length).toBe(2);
    const cancel = button('Cancel and read offline');
    await expect(status).toBeFocused();
    await expect(cancel).toHaveAccessibleDescription(/Rechecking BookOrbit/);
    await expect(cancel).toBeInViewport({ ratio: 1 });
    await page.keyboard.press('Tab');
    await expect(cancel).toBeFocused();
    const aborted = page.waitForEvent('requestfailed', req => req.url() === origin + pull);
    await page.keyboard.press('Enter');
    await expect(dialog).toBeHidden();
    await expect(button('Reading settings')).toBeFocused();
    await expect(content).toHaveText(passage);
    expect(await saved()).toBe(local);
    await page.keyboard.press('PageDown');
    await expect(content).not.toHaveText(passage);
    await aborted;
  } finally {
    reply.resolve();
  }
  const next = await saved();
  expect(next).not.toBe(local);
  await settings();
  await expect(button('Compare again')).toBeFocused();
  await expect(button('Confirm local restore')).toHaveCount(0);
  await expect(dialog.locator('#sync-review')).toBeHidden();
  await page.keyboard.press('Escape');
  expect(await saved()).toBe(next);
  await page.keyboard.press('PageUp');
  await expect(content).toHaveText(passage);
  expect(await saved()).toBe(local);
  expect(peer.calls).toEqual(['GET ' + pull, 'GET ' + pull]);
});

test('stopping a manual push leaves the outcome unknown until a fresh comparison', async ({ page }) => {
  const { peer, status, button, saved, signIn, settings } = await fixture(page, exact);
  await signIn();
  await button('Push local').click();
  const receipt = Promise.withResolvers();
  peer.intercept = async route => {
    if (route.request().method() === 'GET') return route.fulfill({ json: exact });
    peer.record = route.request().postDataJSON();
    await receipt.promise;
    await route.fulfill({ json: { document: documentID, timestamp: 42 } });
  };
  try {
    await button('Confirm push').click();
    await expect.poll(() => peer.record.progress).toBe(start);
    const stop = button('Stop waiting and read offline');
    await expect(stop).toHaveAccessibleDescription(/cannot undo a push/);
    await expect(stop).toBeInViewport({ ratio: 1 });
    await stop.click();
  } finally {
    receipt.resolve();
  }
  peer.intercept = undefined;
  await settings();
  await expect(status).toContainText('may have reached BookOrbit');
  await expect(button('Push local')).toHaveCount(0);
  await button('Compare again').click();
  await expect(status).toContainText('positions match');
  expect(peer.calls).toEqual(['GET ' + pull, 'GET ' + pull, 'PUT ' + push, 'GET ' + pull]);
  expect(await saved()).toBeNull();
});

test('a signed-out restore cannot replace the passage or the next account’s review', async ({ page }) => {
  const { peer, dialog, status, button, saved, signIn } = await fixture(page, exact);
  const content = page.locator('#content');
  await page.keyboard.press('PageDown');
  const local = await saved();
  const passage = await content.textContent();
  await signIn();
  await button('Use remote').click();
  const reply = Promise.withResolvers();
  const finished = Promise.withResolvers();
  peer.intercept = async route => {
    await reply.promise;
    try { await route.fulfill({ json: exact }); } finally { finished.resolve(); }
  };
  try {
    await button('Confirm local restore').click();
    await expect.poll(() => peer.calls.length).toBe(2);
    await button('Sign out').click();
    await expect(status).toContainText('Signed out');
    await expect(dialog.getByLabel('Sync username')).toHaveValue('');
    await expect(dialog.getByLabel('Sync password')).toHaveValue('');
    await button('Back to reading').click();
    peer.intercept = undefined;
    peer.user = 'second-reader';
    peer.record = { ...exact, progress: otherPassage };
    await signIn();
    await expect(dialog.locator('#sync-remote')).toContainText('Chapter 2 · Byte 439');
  } finally {
    reply.resolve();
  }
  await finished.promise;
  await expect(dialog.locator('#sync-remote')).toContainText('Chapter 2 · Byte 439');
  await expect(button('Confirm local restore')).toHaveCount(0);
  await button('Back to reading').click();
  await expect(content).toHaveText(passage);
  expect(await saved()).toBe(local);
  expect(peer.calls).toEqual(Array(3).fill('GET ' + pull));
});

test('no sync credentials on HTTP and rejected sync login never redirects or reveals the response', async ({ page }) => {
  const { peer, dialog, status, button, signIn, saved } = await fixture(page, exact);
  peer.intercept = route => route.fulfill({ status: 401, body: 'private error detail' });
  await signIn();
  await expect(status).toContainText('sign-in rejected');
  await expect(dialog.getByLabel('Sync username')).toHaveValue('');
  await expect(dialog.getByLabel('Sync password')).toHaveValue('');
  await expect(dialog).not.toContainText('private error detail');
  peer.intercept = route => route.fulfill({ status: 302, headers: { Location: '/forbidden/test' } });
  await dialog.getByLabel('Sync username').fill('progress-only');
  await dialog.getByLabel('Sync password').fill('sync-password');
  await button('Sign in and compare').click();
  await expect(status).toContainText('Could not verify');
  await expect(status).toBeFocused();
  await expect(status).toContainText('sign in again when connected');
  await expect(button('Back to reading')).toBeInViewport({ ratio: 1 });
  expect(peer.calls).toEqual(['GET ' + pull, 'GET ' + pull]);
  expect(await saved()).toBeNull();
  await page.unrouteAll({ behavior: 'wait' });
  await page.goto('/?sample=epub');
  await expect(page.locator('#content')).toContainText('The Harbour Bell');
  await button('Reading settings').click();
  await button('KOReader Sync').click();
  await expect(dialog).toContainText('trusted BookOrbit HTTPS site');
  await expect(dialog.getByLabel('Sync username')).toBeHidden();
  await expect(button('Sign in and compare')).toHaveCount(0);
});

test.describe('touch review', () => {
  test.use({ isMobile: true, hasTouch: true });
  test('expiry during the push recheck discards the decision and allows a fresh login', async ({ page }) => {
    const { peer, dialog, status, button, saved, signIn } = await fixture(page, exact);
    const content = page.locator('#content');
    await button('Next page').tap();
    const passage = await content.textContent();
    const local = await saved();
    await signIn();
    await button('Push local').tap();
    const reply = Promise.withResolvers();
    peer.intercept = async route => {
      await reply.promise;
      await route.fulfill({ status: 403, body: 'private server response' });
    };
    try {
      await button('Confirm push').tap();
      await expect.poll(() => peer.calls.length).toBe(2);
    } finally {
      reply.resolve();
    }
    await expect(status).toContainText('Sign in again');
    await expect(dialog).not.toContainText('private server response');
    await expect(dialog.locator('#sync-review')).toBeHidden();
    await expect(button('Confirm push')).toHaveCount(0);
    await expect(dialog.getByLabel('Sync password')).toHaveValue('');
    await button('Back to reading').tap();
    await expect(content).toHaveText(passage);
    expect(await saved()).toBe(local);
    await button('Previous page').tap();
    await expect(content).toContainText('The Harbour Bell');
    peer.intercept = undefined;
    await signIn();
    await expect(status).toContainText('positions differ');
    await expect(button('Confirm push')).toHaveCount(0);
    await expect(button('Use remote')).toBeVisible();
    expect(peer.calls).toEqual(Array(3).fill('GET ' + pull));
  });

  test('a new server save blocks a pending push and a lost receipt requires another comparison', async ({ page }) => {
    const { peer, dialog, status, button, saved, signIn } = await fixture(page, {});
    const content = page.locator('#content');
    await button('Next page').tap();
    const local = await saved();
    const passage = await content.textContent();
    await signIn();
    await button('Push local').tap();
    peer.record = exact;
    await button('Confirm push').tap();
    await expect(status).toContainText('BookOrbit progress changed');
    await expect(button('Compare again')).toBeInViewport({ ratio: 1 });
    // A late activation of the previous action cannot recreate its confirmation.
    await dialog.locator('#sync-push').evaluate(button => button.click());
    await expect(button('Confirm push')).toHaveCount(0);
    await expect(button('Push local')).toHaveCount(0);
    expect(peer.calls).toEqual(Array(2).fill('GET ' + pull));
    expect(await saved()).toBe(local);
    await button('Compare again').tap();
    await expect(dialog.locator('#sync-remote')).toContainText('Chapter 1 · Byte 54');
    await expect(button('Confirm push')).toHaveCount(0);
    await button('Push local').tap();
    peer.intercept = route => {
      if (route.request().method() === 'GET') return route.fulfill({ json: peer.record });
      peer.record = route.request().postDataJSON();
      return route.abort('connectionreset');
    };
    await button('Confirm push').tap();
    await expect(status).toContainText('Push outcome unknown');
    await expect(button('Compare again')).toBeInViewport({ ratio: 1 });
    await expect(button('Push local')).toHaveCount(0);
    peer.intercept = undefined;
    await button('Compare again').tap();
    await expect(status).toContainText('positions match');
    await button('Back to reading').tap();
    await expect(content).toHaveText(passage);
    expect(await saved()).toBe(local);
    expect(peer.calls).toEqual([...Array(4).fill('GET ' + pull), 'PUT ' + push, 'GET ' + pull]);
  });

  test('a dropped comparison clears the old review and allows offline reading and explicit retry', async ({ page }) => {
    const { peer, status, button, saved, signIn, settings } = await fixture(page, exact);
    const content = page.locator('#content');
    await button('Next page').tap();
    const local = await saved();
    const passage = await content.textContent();
    await signIn();
    await expect(button('Use remote')).toBeVisible();
    const reply = Promise.withResolvers();
    peer.intercept = async route => {
      await reply.promise;
      await route.abort('internetdisconnected');
    };
    try {
      await button('Compare again').tap();
      await expect.poll(() => peer.calls.length).toBe(2);
      await expect(button('Cancel and read offline')).toBeInViewport({ ratio: 1 });
      await expect(button('Use remote')).toHaveCount(0);
    } finally {
      reply.resolve();
    }
    await expect(status).toContainText('Keep reading offline');
    await expect(status).toBeInViewport({ ratio: 1 });
    await expect(button('Back to reading')).toBeInViewport({ ratio: 1 });
    await expect(button('Use remote')).toHaveCount(0);
    await button('Back to reading').tap();
    await expect(content).toHaveText(passage);
    expect(await saved()).toBe(local);
    await button('Previous page').tap();
    await expect(content).toContainText('The Harbour Bell');
    await settings();
    expect(peer.calls).toEqual(['GET ' + pull, 'GET ' + pull]);
    peer.intercept = undefined;
    await button('Compare again').tap();
    await expect(status).toContainText('positions differ');
    await expect(button('Use remote')).toBeVisible();
    expect(await saved()).toBe('2:0:0');
    expect(peer.calls).toEqual(Array(3).fill('GET ' + pull));
  });

  test('all decisions remain reachable by touch and storage failure leaves the passage intact', async ({ page }) => {
    const { dialog, status, button, peer, saved } = await fixture(page, exact);
    const content = page.locator('#content');
    const before = await content.textContent();
    await button('Reading settings').tap();
    await expect(button('KOReader Sync')).toBeInViewport({ ratio: 1 });
    await expect(button('KOReader Sync')).toHaveAccessibleDescription('BookOrbit');
    await button('KOReader Sync').tap();
    await dialog.getByLabel('Sync username').fill('progress-only');
    const password = dialog.getByLabel('Sync password');
    await password.fill('sync-password');
    const toggle = button('Show password');
    await expect(toggle).toBeInViewport({ ratio: 1 });
    const { width, height } = await toggle.boundingBox();
    expect(Math.min(width, height)).toBeGreaterThanOrEqual(44);
    await toggle.tap();
    await expect(password).toHaveAttribute('type', 'text');
    await page.evaluate(() => {
      Object.defineProperty(document, 'hidden', { configurable: true, value: true });
      document.dispatchEvent(new Event('visibilitychange'));
      delete document.hidden;
      document.dispatchEvent(new Event('visibilitychange'));
    });
    await expect(password).toHaveAttribute('type', 'password');
    await expect(toggle).toBeVisible();
    expect(peer.calls).toEqual([]);
    await button('Sign in and compare').tap();
    await expect(status).toContainText('positions differ');
    expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    await button('Use remote').tap();
    await expect(button('Confirm local restore')).toBeInViewport();
    await page.evaluate(() => {
      const save = Storage.prototype.setItem;
      Storage.prototype.setItem = function (key, value) {
        if (key.startsWith('sinopia:progress:')) throw new DOMException('denied', 'SecurityError');
        return save.call(this, key, value);
      };
    });
    await button('Confirm local restore').tap();
    await expect(status).toContainText('storage unavailable');
    await button('Back to reading').tap();
    await expect(content).toHaveText(before);
    expect(await saved()).toBeNull();
    expect(peer.puts).toEqual([]);
  });
});
