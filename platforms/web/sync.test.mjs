import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const { EpubBook, initSync, sync_key } = await import(pathToFileURL(resolve(out, 'sinopia_web.js')));
initSync({ module: readFileSync(resolve(out, 'sinopia_web_bg.wasm')) });
const epub = readFileSync('examples/the-tide-clock.epub');

test('BookOrbit uses the KOReader sampled document ID and separate sync password digest', () => {
  const book = new EpubBook(epub);
  // Same disposable EPUB and sync account as tests/conformance/bookorbit.py.
  assert.equal(book.sync_document, 'cb7cb42d05988b4a87504f2163a6af36');
  assert.equal(sync_key('sync-password'), 'd513c70327c5e88a445a05cae1aed964');
  assert.notEqual(book.book_id, book.sync_document);
  assert.equal(book.sync_review('malformed', undefined, 0.2), undefined);
  assert.equal(book.sync_review('2:0:0', 'unknown', undefined), undefined);
  assert.equal(book.sync_review('2:0:0', undefined, NaN), undefined);
  const review = book.sync_review('2:0:0', 'unknown', 0.75);
  assert.equal(review.outgoing, undefined);
  assert.equal(review.confirm(true, '2:0:0', 'record', 'record'), false);
  assert.equal(review.confirm(false, '2:0:0', 'record', 'changed'), false);
  assert.equal(review.confirm(false, '2:1:0', 'record', 'record'), false);
  review.free();
  book.free();
});

test('shared XPointer review handles inline text, approximation and exact push snapshots', () => {
  const book = new EpubBook(epub);
  const anchor = '2:1:439';
  const inline = '/body/DocFragment[2]/body/p[1]/em/text().0';
  const review = book.sync_review(anchor, inline, 0.01);
  assert.deepEqual([...review.target], [0, 54]);
  assert.equal(review.approximate, false);
  assert.match(review.excerpt, /^sea went missing/);
  assert.equal(review.outgoing, '/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25');
  assert.ok(Math.abs(review.fraction - 0.56117) < 0.00001);
  for (const push of [true, false]) {
    assert.ok(review.confirm(push, anchor, 'match', 'match'));
    assert.equal(review.confirm(push, '2:1:440', 'match', 'match'), false);
    assert.equal(review.confirm(push, anchor, 'match', 'changed'), false);
  }
  const same = book.sync_review(anchor, review.outgoing, 0);
  assert.ok(same.same);
  assert.equal(same.outgoing, undefined);
  const estimate = book.sync_review(anchor, undefined, 0.6);
  assert.ok(estimate.approximate);
  assert.deepEqual([...estimate.target], [1, 514]);
  assert.ok(estimate.confirm(false, anchor, 'match', 'match'));
  assert.equal(estimate.confirm(true, anchor, 'match', 'match'), false);
  const empty = book.sync_review(anchor);
  assert.ok(empty.confirm(true, anchor, '{}', '{}'));
  assert.equal(empty.confirm(false, anchor, '{}', '{}'), false);
  for (const item of [review, same, empty, estimate, book]) item.free();
});

test('transport rejects untrusted origins, wrong documents, malformed and excessive records', async t => {
  const { exchange, syncServer } = await import(pathToFileURL(resolve(out, 'sync.mjs')));
  const origin = 'https://books.invalid:8443';
  for (const site of ['file:///reader', 'https://u:p@books.invalid', 'http://books.invalid', 'http://127.0.0.1']) {
    assert.equal(syncServer(site), undefined);
  }
  const site = origin + '/index.html?token=private';
  const account = { server: syncServer(site), user: 'fixture', key: sync_key('sync-password') };
  assert.equal(account.server, origin + '/api/v1/koreader');
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'location');
  Object.defineProperty(globalThis, 'location', { configurable: true, value: { href: site } });
  t.after(() => previous ? Object.defineProperty(globalThis, 'location', previous) : delete globalThis.location);
  const doc = 'cb7cb42d05988b4a87504f2163a6af36';
  let reply;
  const fetch = t.mock.method(globalThis, 'fetch', async (url, options) => {
    const response = new Response(reply.body, { status: reply.status, headers: reply.headers });
    Object.defineProperty(response, 'url', { value: reply.url ?? url });
    return response;
  });
  const { signal } = new AbortController();
  await assert.rejects(exchange(account, '../outside', signal));
  await assert.rejects(exchange({ ...account, server: 'https://other.invalid' }, doc, signal));
  assert.equal(fetch.mock.callCount(), 0);
  for (reply of [
    { body: '{}', status: 404 }, { body: '{}', status: 202 }, { body: '{}', url: origin + '/other' },
    { body: '[]' }, { body: '{"percentage":0.3}' }, { body: '{"document":"other","percentage":0.1}' },
    { body: '{"document":"' + doc + '","percentage":1.01}' },
    { body: '{"document":"' + doc + '","percentage":0.1,"percentag\\u0065":0.2}' },
    { body: '{"document":"' + doc + '","percentage":0.1,"timestamp":-1}' },
    { body: '{}', headers: { 'Content-Length': '16385' } },
    { body: '{}'.padEnd(16385), headers: { 'Content-Encoding': 'gzip', 'Content-Length': '10' } },
  ]) await assert.rejects(exchange(account, doc, signal));
  // A response can have the expected URL even when the page's authority
  // has changed while its body was still arriving.
  const reading = Promise.withResolvers();
  let finish;
  reply = { body: new ReadableStream({
    start(controller) {
      controller.enqueue(new TextEncoder().encode('{}'));
      finish = () => controller.close();
    },
    pull() { reading.resolve(); },
  }) };
  const pending = exchange(account, doc, signal);
  await reading.promise;
  location.href = 'https://other.invalid/';
  finish();
  await assert.rejects(pending);
  location.href = site;
  reply = { body: '{}' };
  assert.deepEqual(await exchange(account, doc, signal), { wire: '{}' });
  for (const { arguments: [url, options] } of fetch.mock.calls) {
    assert.equal(url, account.server + '/syncs/progress/' + doc);
    assert.equal(options.mode, 'same-origin');
    assert.equal(options.credentials, 'omit');
    assert.equal(options.redirect, 'error');
    assert.equal(options.referrerPolicy, 'no-referrer');
    assert.equal(options.cache, 'no-store');
  }
});
