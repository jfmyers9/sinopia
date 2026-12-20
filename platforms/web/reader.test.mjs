import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const { initSync, Reader } = await import(pathToFileURL(resolve(out, 'rustle_web.js')));
initSync({ module: readFileSync(resolve(out, 'rustle_web_bg.wasm')) });

test('WASM matches every desktop X4 Pro page byte for byte', () => {
  const path = 'examples/the-tide-clock.txt';
  const text = readFileSync(path, 'utf8');
  const reader = new Reader(text, 480, 800, 24, 30, 6, 0);
  assert.equal(reader.index_more(100), 3);
  assert.equal(reader.turn(false), false);
  let source = '';
  for (let page = 1; page <= 3; page++) {
    const pgm = execFileSync('cargo', [
      'run', '--quiet', '--locked', '-p', 'rustle-desktop', '--no-default-features',
      '--', path, '--profile', 'x4-pro', '--page', String(page), '--output', '-',
    ]);
    const pixels = Buffer.from(reader.render());
    assert.equal(reader.page, page);
    assert.equal(reader.start, Buffer.byteLength(source));
    source += reader.content;
    assert.ok(pgm.equals(Buffer.concat([Buffer.from('P5\n480 800\n255\n'), pixels])), 'page ' + page);
    assert.equal(reader.last, page === 3);
    assert.equal(reader.turn(true), page < 3);
  }
  assert.equal(source, text);
  assert.equal(reader.go_to_page(1), true);
  assert.equal(reader.start, 0);
  reader.free();
});

test('reflow locates a UTF-8 byte across different page geometries', () => {
  const text = 'Été sur la côte.\r\n'.repeat(120);
  const wide = new Reader(text, 800, 480, 30, 30, 6, 0);
  assert.ok(wide.turn(true));
  const narrow = new Reader(text, 320, 410, 22, 5, 7, 90);
  assert.equal(narrow.index_more(1), undefined);
  const pages = narrow.index_more(500);
  assert.ok(pages > 2);
  const page = narrow.page_at(wide.start);
  assert.ok(narrow.go_to_page(page));
  assert.ok(narrow.start <= wide.start);
  assert.ok(narrow.start + Buffer.byteLength(narrow.content) > wide.start);
  assert.equal(narrow.go_to_page(pages + 1), false);
  assert.ok(narrow.turn(false));
  narrow.free();
  wide.free();
});

test('invalid geometry fails without breaking subsequent readers', () => {
  assert.throws(() => new Reader('Hello', 0, 100, 20, 4, 3, 0), /dimensions/);
  assert.throws(() => new Reader('Hello', 120, 100, 20, 4, 3, 99), /small/);
  const blank = new Reader('', 120, 100, 20, 4, 3, 0);
  assert.equal(blank.index_more(0), 1);
  assert.ok(blank.render().every(gray => gray === 255));
  blank.free();
});
