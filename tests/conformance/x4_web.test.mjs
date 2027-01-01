// Build the simulator example and run platforms/web/build.sh first.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const target = resolve(root, process.env.CARGO_TARGET_DIR || 'target');
const simulator = join(target, 'debug/examples/simulator');
const web = join(target, 'web');
const { EpubBook, initSync } = await import(pathToFileURL(join(web, 'sinopia_web.js')));
initSync({ module: readFileSync(join(web, 'sinopia_web_bg.wasm')) });

function comparePage(path, reader) {
  const pgm = readFileSync(path);
  const header = Buffer.from('P5\n480 800\n255\n');
  assert.deepEqual(pgm.subarray(0, header.length), header);
  const pixels = pgm.subarray(header.length);
  const mono = reader.render_mono1();
  assert.equal(pixels.length, 480 * 800);
  assert.equal(mono.length, 48000);
  assert.ok(pixels.includes(0) && pixels.includes(255), 'blank page');
  // Unpack the WASM rows independently of the simulator's PGM writer.
  for (let i = 0; i < pixels.length; i++) {
    const expected = mono[i >> 3] & (0x80 >> (i & 7)) ? 255 : 0;
    if (pixels[i] !== expected) {
      assert.equal(pixels[i], expected, path + ' at ' + (i % 480) + ',' + Math.floor(i / 480));
    }
  }
}

test('X4 Pro and Web match through tap, swipe, reflow and an interior-anchor restart', t => {
  const dir = mkdtempSync(join(tmpdir(), 'sinopia x4 web '));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const card = join(dir, 'card');
  const id = '9ad7e5a436520384';
  const position = join(card, 'Sinopia', id + '.position');
  function replay(name, script) {
    const frames = join(dir, name);
    execFileSync(simulator, [
      '--device', 'x4-pro', '--root', card, '--script', script, '--frames', frames,
    ], { env: {}, timeout: 45000 });
    return readdirSync(frames).filter(f => f.endsWith('.pgm')).sort().map(f => join(frames, f));
  }

  const bytes = readFileSync(join(web, 'the-tide-clock.epub'));
  const key = 'sinopia:progress:' + id;
  let saved = null;
  const storage = {
    getItem: name => name === key ? saved : null,
    setItem(name, value) { assert.equal(name, key); saved = value; },
  };
  const book = new EpubBook(bytes);
  t.after(() => book.free());
  // At 25 px the second chapter has an interior page boundary.
  replay('prepare', 'select down select');
  const reader = book.layout(480, 800, 25, 31, 6, 0, 'serif');
  t.after(() => reader.free());
  const frames = replay('read',
    'tap:468,400 swipe:left tap:240,400 tap:336,304 tap:336,304 tap:240,496');
  comparePage(frames[0], reader);

  function turn(points, frame, start) {
    const action = reader.page_action(new Uint16Array(points), 100);
    assert.equal(action, 'next');
    assert.ok(reader.turn(true));
    assert.deepEqual([reader.chapter, reader.start, reader.event], [1, start, 'Turn']);
    comparePage(frame, reader);
    assert.ok(reader.should_save_position);
    reader.save_progress(storage);
  }
  turn([468, 400, 468, 400, 468, 400], frames[1], 0);
  turn([400, 400, 80, 400, 80, 400], frames[2], 774);
  assert.equal(saved, '2:1:774');
  assert.equal(readFileSync(position, 'utf8'), saved);

  // The X4 Pro size control grows the default margin with the type size.
  function restore(source, size, margin, frame, start) {
    const [chapter, anchor] = source.saved_position(storage);
    const page = source.layout(480, 800, size, margin, 6, chapter, 'serif');
    t.after(() => page.free());
    page.index_more(1);
    assert.equal(page.restore_anchor(anchor), true);
    assert.equal(page.event, undefined);
    assert.equal(page.should_save_position, false);
    assert.equal(page.start, start);
    assert.ok(page.position_excerpt(anchor).startsWith('seventy feet above the street.'));
    assert.equal(Buffer.from(page.export_position(anchor)).toString(), saved);
    comparePage(frame, page);
  }
  restore(book, 27, 33, frames.at(-1), 650);

  // Reopen both books from their own saves. Shrinking back puts bytes 650
  // and 774 on different pages, exposing a restore that snapped to page start.
  const restart = replay('restart', 'tap:240,400 tap:144,304 tap:144,304 tap:240,496');
  const reopened = new EpubBook(bytes);
  t.after(() => reopened.free());
  restore(reopened, 27, 33, restart[0], 650);
  restore(reopened, 25, 31, restart.at(-1), 774);
  assert.equal(readFileSync(position, 'utf8'), saved);
});

test('publisher indents and scene breaks match in Web and the portable X4 reader', t => {
  const dir = mkdtempSync(join(tmpdir(), 'sinopia spacing '));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = join(dir, 'publisher.epub');
  execFileSync('python3', ['-B', join(root, 'tests/conformance/paragraphs.py'), path]);
  const frames = join(dir, 'frames');
  execFileSync(simulator, [
    '--device', 'x4-pro', '--book', path, '--root', join(dir, 'card'),
    '--frames', frames, '--script', 'right left',
  ], { env: {}, timeout: 45000 });
  const pages = readdirSync(frames).filter(f => f.endsWith('.pgm')).sort();
  assert.equal(pages.length, 3);
  const book = new EpubBook(readFileSync(path));
  t.after(() => book.free());
  const reader = book.layout(480, 800, 24, 30, 6, 0, 'serif');
  t.after(() => reader.free());
  comparePage(join(frames, pages[0]), reader);
  for (const [index, next] of [[1, true], [2, false]]) {
    assert.ok(reader.turn(next));
    assert.equal(reader.event, 'Turn');
    assert.equal(reader.should_save_position, true);
    comparePage(join(frames, pages[index]), reader);
  }
  assert.deepEqual([reader.chapter, reader.start], [0, 0]);
  assert.deepEqual(readFileSync(join(frames, pages[0])), readFileSync(join(frames, pages[2])));
});
