import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const { initSync, EpubBook, Reader } = await import(pathToFileURL(resolve(out, 'sinopia_web.js')));
initSync({ module: readFileSync(resolve(out, 'sinopia_web_bg.wasm')) });

function northern() {
  return new EpubBook(readFileSync('examples/northern-reach.epub'));
}

test('a linked glyph wins over an edge tap, without consuming a swipe or hold', () => {
  const book = northern();
  const reader = book.layout(480, 800, 24, 2, 9);
  const plain = reader.render();
  const decorated = reader.render_links();
  const ink = plain.findIndex((p, i) => p !== decorated[i]);
  assert.ok(ink >= 0);
  const x = ink % 480 + 5, y = Math.floor(ink / 480) - 10;
  const points = new Uint16Array([x, y, x, y, x, y]);
  assert.equal(reader.page_action(points, 50), 'previous');
  assert.equal(reader.note_at(points, 500), undefined);
  assert.equal(reader.note_at(new Uint16Array([x, y, x + 80, y, x + 80, y]), 50), undefined);
  assert.equal(reader.note_at(new Uint16Array([x, y, x + 80, y, x, y]), 50), undefined);
  const note = reader.note_at(points, 50);
  assert.equal(note.title, 'Footnote');
  assert.match(note.text, /High water/);
  assert.equal(note.target[0], 1);
  const links = reader.notes();
  assert.deepEqual(links.items, ['tide table']);
  assert.ok(links.choose(reader, 0));
  assert.equal(links.text, note.text);
  assert.deepEqual(links.target, note.target);
  assert.ok(links.back(reader));
  assert.deepEqual(links.items, ['tide table']);
  assert.equal(reader.event, undefined);
  assert.equal(reader.should_save_position, false);
  assert.deepEqual(reader.render_links(), decorated);
  assert.equal(book.history_target(false), undefined);
  links.free();
  note.free();
  reader.free();
  book.free();
});

test('history rejects stale destinations and keeps exact mid-page bytes after reflow', () => {
  const book = northern();
  const origin = book.layout(480, 800, 24, 2, 9);
  const target = book.layout(480, 800, 24, 2, 9, 1);
  const anchor = origin.content.indexOf('At half tide');
  const byte = target.content.indexOf('High water');
  assert.ok(anchor > 0 && byte > 0);
  assert.ok(book.commit_jump(origin, anchor, target, byte));
  assert.equal(target.event, 'Jump');
  assert.equal(target.should_save_position, true);
  assert.deepEqual([...book.history_target(false)], [0, anchor]);
  const reflow = book.layout(640, 900, 27, 12, 11);
  assert.equal(book.commit_jump(target, byte, reflow, 0, false), false);
  assert.equal(book.history_target(true), undefined);
  assert.deepEqual([...book.history_target(false)], [0, anchor]);
  assert.ok(book.commit_jump(target, byte, reflow, anchor, false));
  assert.deepEqual([...book.history_target(true)], [1, byte]);
  assert.equal(book.history_target(false), undefined);
  const plain = new Reader('Sea', 480, 800, 24, 2, 9, 0);
  assert.equal(plain.notes(), undefined);
  assert.deepEqual(plain.render_links(), plain.render());
  assert.equal(book.commit_jump(reflow, anchor, plain, 0, true), false);
  assert.deepEqual([...book.history_target(true)], [1, byte]);
  for (const item of [plain, reflow, target, origin, book]) item.free();
});
