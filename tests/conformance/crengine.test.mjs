// Compare the shipped WASM mapper to the offline crengine capture. No server.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const { EpubBook, initSync } = await import(pathToFileURL(resolve(out, 'sinopia_web.js')));
initSync({ module: readFileSync(resolve(out, 'sinopia_web_bg.wasm')) });

test('Web resolves crengine bookmarks and produces the recorded indexed XPointers', t => {
  const book = new EpubBook(readFileSync('examples/the-tide-clock.epub'));
  t.after(() => book.free());
  const rows = readFileSync('tools/koreader/interop/crengine.tsv', 'utf8').trim().split('\n').slice(1);
  let matched = 0, skippedNav = 0;
  for (const line of rows) {
    const [dom, , , , chapter, byte, pointer, excerpt] = line.split('\t');
    // Choose a percentage far from most boundaries. Only exact anchors count.
    const review = book.sync_review('2:0:18', pointer, 0.5);
    try {
      if (chapter === '-') {
        assert.equal(review.approximate, true, pointer);
        assert.equal(review.outgoing, undefined, pointer);
        skippedNav++;
        continue;
      }
      assert.equal(review.approximate, false, pointer);
      assert.deepEqual([...review.target], [Number(chapter), Number(byte)], pointer);
      assert.ok(review.excerpt.startsWith(JSON.parse(excerpt)), pointer);
      if (dom === '20260812') {
        const sending = book.sync_review('2:' + chapter + ':' + byte, undefined, undefined);
        try {
          assert.equal(sending.outgoing, pointer);
        } finally {
          sending.free();
        }
      }
      matched++;
    } finally {
      review.free();
    }
  }
  assert.deepEqual([matched, skippedNav], [49, 4]);
});
