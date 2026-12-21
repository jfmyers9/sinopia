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
