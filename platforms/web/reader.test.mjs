import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';
import { crc32, deflateRawSync } from 'node:zlib';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const { EpubCache } = await import(pathToFileURL(resolve(out, 'cache.mjs')));
const { initSync, Reader, EpubBook } = await import(pathToFileURL(resolve(out, 'sinopia_web.js')));
initSync({ module: readFileSync(resolve(out, 'sinopia_web_bg.wasm')) });

test('WASM matches every desktop X4 Pro page byte for byte', () => {
  const path = 'examples/the-tide-clock.txt';
  const text = readFileSync(path, 'utf8');
  const reader = new Reader(text, 480, 800, 24, 30, 6, 0);
  assert.equal(reader.index_more(100), 3);
  assert.equal(reader.turn(false), false);
  let source = '';
  for (let page = 1; page <= 3; page++) {
    const pgm = execFileSync('cargo', [
      'run', '--quiet', '--locked', '-p', 'sinopia', '--no-default-features',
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

test('both formats match desktop Sans at X4 Pro geometry and fall back to the original Serif', () => {
  for (const ext of ['txt', 'epub']) {
    const path = 'examples/the-tide-clock.' + ext;
    const source = readFileSync(path);
    const epub = ext === 'epub' ? new EpubBook(source) : undefined;
    function pixels(face, margin = 2) {
      const reader = epub
        ? epub.layout(480, 800, 24, margin, 9, 0, face)
        : new Reader(source.toString(), 480, 800, 24, margin, 9, 0, face);
      const frame = Buffer.from(reader.render());
      reader.free();
      return frame;
    }
    const original = pixels();
    assert.ok(original.equals(pixels('serif')));
    assert.ok(original.equals(pixels('missing')));
    const sans = pixels('sans');
    assert.ok(!sans.equals(original));
    const wide = pixels('sans', 48);
    assert.ok(!wide.equals(sans));
    const pgm = execFileSync('cargo', [
      'run', '--quiet', '--locked', '-p', 'sinopia', '--no-default-features',
      '--', path, '--profile', 'x4-pro', '--font', 'crates/sinopia-fonts/fonts/LiberationSans-Regular.ttf',
      '--font-size', '24', '--margin', '48', '--line-gap', '9', '--page', '1', '--output', '-',
    ]);
    assert.ok(pgm.equals(Buffer.concat([Buffer.from('P5\n480 800\n255\n'), wide])), ext);
    epub?.free();
  }
});

test('both bundled faces match desktop EPUB pages on all four panel profiles', () => {
  const path = 'examples/the-tide-clock.epub';
  const book = new EpubBook(readFileSync(path));
  const profiles = [
    ['x4-pro', 480, 800, 24], ['waveshare', 800, 480, 24],
    ['pw5', 1236, 1648, 42], ['pw6', 1264, 1680, 44],
  ];
  for (const [name, width, height, size] of profiles) {
    const header = Buffer.from(`P5\n${width} ${height}\n255\n`);
    for (const face of ['serif', 'sans']) {
      const reader = book.layout(width, height, size, 28, 9, 0, face);
      for (const page of [1, 2]) {
        if (page === 2) assert.ok(reader.turn(true));
        const expected = execFileSync('cargo', [
          'run', '--quiet', '--locked', '-p', 'sinopia', '--no-default-features',
          '--', path, '--profile', name, '--typeface', face, '--margin', '28',
          '--line-gap', '9', '--page', String(page), '--output', '-',
        ], { maxBuffer: width * height + 1024 });
        const actual = Buffer.concat([header, Buffer.from(reader.render())]);
        assert.ok(expected.equals(actual), `${name} ${face} page ${page}`);
      }
      reader.free();
    }
  }
  book.free();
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

test('on-demand EPUB chapters match global desktop exports in both directions', () => {
  const path = 'examples/the-tide-clock.epub';
  const bytes = readFileSync(path);
  assert.throws(() => new EpubBook(bytes.subarray(0, 20)), /archive/);
  const book = new EpubBook(bytes);
  assert.equal(book.title, 'The Tide Clock');
  assert.equal(book.author, 'Sinopia');
  assert.deepEqual(book.chapters, ['The Harbour Bell', 'The Green Buoy', 'The Other Key']);
  const reader = book.layout(480, 800, 25, 31, 6);
  const pages = [];
  let text = '';
  for (let i = 0; i < book.chapters.length; i++) {
    assert.equal(reader.chapter, i);
    const count = reader.index_more(100);
    let chapter = '';
    for (let page = 1; page <= count; page++) {
      const pgm = execFileSync('cargo', [
        'run', '--quiet', '--locked', '-p', 'sinopia', '--no-default-features',
        '--', path, '--font-size', '25', '--page', String(pages.length + 1), '--output', '-',
      ]);
      assert.equal(reader.page, page);
      assert.equal(reader.start, Buffer.byteLength(chapter));
      assert.ok(pgm.subarray(-384000).equals(Buffer.from(reader.render())));
      pages.push(reader.content);
      chapter += reader.content;
      assert.equal(reader.turn(true), page < count || i + 1 < book.chapters.length);
    }
    text += chapter;
  }
  assert.ok(pages.length > 3);
  assert.ok(!text.includes('Contents'));
  assert.ok(text.includes('the sea went missing'));
  for (const content of pages.slice(0, -1).reverse()) {
    assert.ok(reader.turn(false));
    assert.equal(reader.content, content);
  }
  assert.ok(reader.first);
  assert.ok(!reader.turn(false));
  const larger = book.layout(480, 800, 36, 45, 9, 1);
  assert.equal(larger.chapter, 1);
  assert.equal(larger.start, 0);
  reader.go_to_chapter(1);
  assert.ok(larger.index_more(100) > reader.index_more(100));
  book.free();
  assert.ok(larger.content.startsWith('The Green Buoy'));
  assert.ok(larger.turn(false));
  assert.equal(larger.chapter, 0);
  larger.free();
  reader.free();
});

test('corrupt and oversized chapters fail only on demand, without losing the visible page', () => {
  const bytes = readFileSync('examples/the-tide-clock.epub');
  const limited = new EpubBook(bytes, 900);
  const reader = limited.layout(480, 800, 24, 30, 6);
  assert.equal(reader.index_more(100), 1);
  const first = reader.content;
  assert.throws(() => reader.turn(true), /limits/);
  assert.equal(reader.content, first);
  assert.ok(reader.go_to_chapter(2));
  assert.ok(reader.last);
  assert.throws(() => reader.go_to_chapter(3), /range/);
  reader.free();
  limited.free();
  bytes[bytes.indexOf('Nell')] ^= 1;
  const damaged = new EpubBook(bytes);
  const direct = damaged.layout(480, 800, 24, 30, 6, 1);
  assert.throws(() => direct.turn(false), /archive/);
  assert.equal(direct.chapter, 1);
  direct.free();
  damaged.free();
});

test('local Web Storage resumes each format by content and survives reflow', () => {
  const values = new Map();
  const storage = {
    getItem: key => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
  };
  const text = 'Å ship at sea.\n'.repeat(200);
  const open = value => new Reader(value, 480, 800, 24, 30, 6, 0);
  const first = open(text);
  assert.equal(first.saved_start(storage), undefined);
  first.turn(true);
  const start = first.start;
  first.save_progress(storage);
  first.free();
  const other = open(text.replace('sea', 'bay'));
  assert.equal(other.saved_start(storage), undefined);
  other.free();

  const bytes = readFileSync('examples/the-tide-clock.epub');
  const epub = new EpubBook(bytes);
  const before = epub.layout(320, 410, 22, 5, 7);
  before.go_to_chapter(1);
  before.turn(true);
  assert.equal(before.chapter, 1);
  const saved = before.start;
  before.save_progress(storage);
  before.free();
  epub.free();
  assert.equal(values.size, 2);
  const reopened = new EpubBook(bytes);
  const pos = reopened.saved_position(storage);
  assert.deepEqual([...pos], [1, saved]);
  const after = reopened.layout(480, 800, 26, 20, 8, pos[0]);
  assert.equal(after.saved_start(storage), saved);
  after.index_more(100);
  after.go_to_page(after.page_at(saved));
  assert.equal(after.chapter, 1);
  assert.ok(after.start <= saved && after.start + Buffer.byteLength(after.content) > saved);
  reopened.free();
  after.free();

  const second = open(text);
  assert.equal(second.saved_start(storage), start);
  second.save_progress(storage);
  assert.equal(second.saved_start(storage), 0);
  for (const value of ['invalid', '2:-:20', '1:4:37', '1:-:1', '1:-:99999999']) {
    assert.equal(second.saved_start({ getItem: () => value }), undefined);
  }
  assert.throws(() => second.saved_start({ getItem() { throw Error('denied'); } }), /denied/);
  assert.throws(() => second.save_progress({ setItem() { throw Error('quota'); } }), /quota/);
  assert.ok(second.turn(true));
  second.free();
});

test('WASM exports only visible EPUB anchors as exact device record bytes', () => {
  const text = new Reader('Plain text', 480, 800, 25, 31, 6, 0);
  assert.equal(text.export_position(0), undefined);
  text.free();

  const book = new EpubBook(readFileSync('examples/the-tide-clock.epub'));
  const reader = book.layout(480, 800, 25, 31, 6, 1);
  assert.equal(reader.book_id, '9ad7e5a436520384');
  const before = reader.content;
  const byte = Buffer.byteLength(before.slice(0, before.indexOf('“')));
  assert.equal(reader.export_position(byte + 1), undefined); // inside a UTF-8 quotation mark
  assert.equal(reader.export_position(Buffer.byteLength(before)), undefined);
  assert.deepEqual(Buffer.from(reader.export_position(0)), Buffer.from('2:1:0'));
  assert.equal(reader.content, before);
  assert.deepEqual(effects(reader), [undefined, false, false]);
  assert.ok(reader.turn(true));
  const anchor = reader.start;
  assert.equal(reader.export_position(0), undefined);
  assert.deepEqual(Buffer.from(reader.export_position(anchor)), Buffer.from('2:1:' + anchor));
  assert.deepEqual(effects(reader), ['Turn', true, true]);
  reader.free();

  const narrow = book.layout(320, 410, 22, 5, 7, 1);
  narrow.index_more(100);
  assert.ok(narrow.restore_anchor(anchor));
  assert.ok(narrow.start < anchor);
  narrow.reflowed();
  assert.deepEqual(Buffer.from(narrow.export_position(anchor)), Buffer.from('2:1:' + anchor));
  assert.deepEqual(effects(narrow), ['Reflow', true, false]);
  narrow.free();
  book.free();
});

test('position files require a matching EPUB and a canonical record, then an exact visible UTF-8 anchor', () => {
  const source = new EpubBook(readFileSync('examples/the-tide-clock.epub'));
  const name = source.book_id + '.position';
  const bytes = Buffer.from('2:1:19');
  for (const file of [name.toUpperCase(), '0000000000000000.position', name + '.txt', '../' + name]) {
    assert.equal(source.position_file(file, bytes), undefined);
  }
  for (const record of ['', '1:1:19', '1:-:19', '2:-:19', '2:1:-1', '2:1:+19', '2:01:19',
    '2:1:019', '2:1:19\n', '2:3:0', '2:1:4294967296', '2:1:18446744073709551616']) {
    assert.equal(source.position_file(name, Buffer.from(record)), undefined, record);
  }
  assert.equal(source.position_file(name, Buffer.from([255])), undefined);
  const [chapter, byte] = source.position_file(name, bytes);
  assert.deepEqual([chapter, byte], [1, 19]);
  const candidate = source.layout(480, 800, 24, 30, 6, chapter);
  candidate.index_more(100);
  const writes = [];
  const storage = { setItem: (key, value) => writes.push([key, value]) };
  for (const invalid of [17, 18, 999999]) {
    assert.equal(candidate.restore_anchor(invalid), false);
    assert.equal(candidate.position_excerpt(invalid), undefined);
    assert.throws(() => candidate.save_anchor(invalid, storage), /Invalid position/);
  }
  assert.ok(candidate.restore_anchor(byte));
  assert.match(candidate.position_excerpt(byte), /^Dad/);
  assert.throws(() => candidate.save_anchor(byte, { setItem() { throw Error('Quota'); } }), /Quota/);
  assert.deepEqual(writes, []);
  candidate.save_anchor(byte, storage);
  assert.deepEqual(writes, [['sinopia:progress:' + source.book_id, '2:1:19']]);
  assert.deepEqual(effects(candidate), [undefined, false, false]);
  candidate.free();
  source.free();
});

test('previous EPUB progress migrates to a direct spine position on first reopen', () => {
  const oldKey = 'rustle:progress:8ba99b939a7053a0';
  const values = new Map([[oldKey, '1:1:22']]);
  const storage = {
    get length() { return values.size; },
    key: index => [...values.keys()][index],
    getItem: key => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
  };
  const bytes = readFileSync('examples/the-tide-clock.epub');
  const book = new EpubBook(bytes);
  assert.deepEqual([...book.saved_position(storage)], [1, 22]);
  const currentKey = [...values.keys()].find(key => key.startsWith('sinopia:progress:'));
  assert.equal(values.get(currentKey), '2:1:22');
  assert.equal(values.get(oldKey), '1:1:22');
  values.set(currentKey.replace('sinopia:', 'rustle:'), '2:1:23');
  const reader = book.layout(480, 800, 24, 30, 6, 1);
  assert.equal(reader.saved_start(storage), 22);
  values.delete(currentKey);
  assert.equal(reader.saved_start(storage), 23);
  reader.free();
  book.free();
  // Damage a different chapter. Its directory fingerprint is still the
  // same, so the migrated record must resolve without decoding it again.
  bytes[bytes.indexOf('Nell')] ^= 1;
  const reopened = new EpubBook(bytes);
  assert.deepEqual([...reopened.saved_position(storage)], [1, 23]);
  reopened.free();
});

// Append a replacement entry before the sample's ZIP directory. Keep all
// other entries and point the middle chapter's record at the new payload.
function longChapter(damage = false) {
  const sample = readFileSync('examples/the-tide-clock.epub');
  const name = Buffer.from('OPS/text/part 2.xhtml');
  const directory = sample.readUInt32LE(sample.length - 6);
  const tail = Buffer.from(sample.subarray(directory));
  const record = tail.indexOf(name) - 46;
  const old = tail.readUInt32LE(record + 42);
  const local = Buffer.from(sample.subarray(old, old + 30 + name.length));
  const xml = Buffer.from('<html><body><h1>Open water</h1><p>' +
    'Café &amp; sea 🌊 over the <em>horizon</em>. '.repeat(4000) + '</p></body></html>');
  const compressed = deflateRawSync(xml);
  const crc = (crc32(xml) ^ Number(damage)) >>> 0;
  for (const [header, at] of [[local, 14], [tail, record + 16]]) {
    header.writeUInt32LE(crc, at);
    header.writeUInt32LE(compressed.length, at + 4);
    header.writeUInt32LE(xml.length, at + 8);
  }
  tail.writeUInt32LE(directory, record + 42);
  tail.writeUInt32LE(directory + local.length + compressed.length, tail.length - 6);
  return Buffer.concat([sample.subarray(0, directory), local, compressed, tail]);
}

test('long streamed chapter supports seeking, reverse transitions and reflow from local progress', () => {
  const bytes = longChapter();
  const values = new Map();
  const storage = {
    getItem: key => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
  };
  const book = new EpubBook(bytes);
  const reader = book.layout(480, 800, 24, 30, 6, 1);
  const first = reader.content;
  let count;
  do { count = reader.index_more(10); } while (!count);
  assert.ok(count > 100);
  assert.equal(reader.content, first);
  assert.ok(reader.go_to_page(count - 1));
  reader.save_progress(storage);
  const anchor = reader.start;
  assert.ok(reader.turn(true));
  const last = reader.content;
  assert.ok(reader.turn(true));
  assert.equal(reader.chapter, 2);
  assert.ok(reader.turn(false));
  assert.equal(reader.content, last);
  assert.ok(reader.go_to_page(1));
  assert.equal(reader.content, first);
  reader.free();
  book.free();

  const reopened = new EpubBook(bytes);
  assert.deepEqual([...reopened.saved_position(storage)], [1, anchor]);
  const next = reopened.layout(400, 640, 28, 30, 6, 1);
  while (!next.page_at(anchor)) {
    if (next.index_more(2)) break;
  }
  assert.ok(next.valid_start(anchor));
  assert.ok(next.go_to_page(next.page_at(anchor)));
  assert.ok(next.start <= anchor && next.start + Buffer.byteLength(next.content) > anchor);
  next.free();
  reopened.free();
});

test('review bounds file reads and indexing and releases superseded or cancelled candidates', async t => {
  const { createPositionReview } = await import(pathToFileURL(resolve(out, 'position.mjs')));
  const source = new EpubBook(longChapter());
  const reader = source.layout(480, 800, 24, 30, 6, 0);
  const original = reader.content;
  const controls = new Map();
  function get(id) {
    if (!controls.has(id)) controls.set(id, {});
    return controls.get(id);
  }
  get('tools').open = true;
  const storage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  const writes = [];
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true, value: { getItem: () => null, setItem: (_, value) => writes.push(value) },
  });
  t.after(() => storage ? Object.defineProperty(globalThis, 'localStorage', storage) : delete globalThis.localStorage);
  const timers = new Set();
  t.mock.method(globalThis, 'setTimeout', fn => { timers.add(fn); return fn; });
  t.mock.method(globalThis, 'clearTimeout', fn => timers.delete(fn));
  t.mock.method(performance, 'now', () => 0);
  const free = t.mock.method(Reader.prototype, 'free');
  const index = t.mock.method(Reader.prototype, 'index_more');
  let applied;
  const review = createPositionReview({
    get, current: () => ({ reader, source, anchor: 0 }),
    layout: chapter => source.layout(480, 800, 24, 30, 6, chapter),
    apply: next => { applied = next; },
  });
  function choose(arrayBuffer, size = 9) {
    get('position-file').files = [{ name: source.book_id + '.position', size, arrayBuffer }];
    get('position-file').onchange();
  }
  review.show();
  const oversized = t.mock.fn();
  choose(oversized, 34);
  assert.equal(oversized.mock.callCount(), 0);
  let resolveFile;
  choose(() => new Promise(resolve => { resolveFile = resolve; }));
  choose(async () => Buffer.from('2:1:99000'));
  await Promise.resolve();
  assert.deepEqual(index.mock.calls.map(c => c.arguments[0]), Array(8).fill(1));
  assert.equal(get('position-apply').disabled, true);
  const [stale] = timers;
  resolveFile(Buffer.from('2:1:0'));
  await Promise.resolve();
  assert.equal(get('position-apply').disabled, true);
  review.dismiss();
  assert.equal(timers.size, 0);
  stale();
  assert.equal(index.mock.callCount(), 8);
  assert.equal(free.mock.callCount(), 1);
  assert.equal(reader.content, original);
  assert.equal(applied, undefined);
  assert.deepEqual(writes, []);
  reader.free();
  source.free();
});

test('late CRC failure stops lookahead without losing the displayed page', () => {
  const book = new EpubBook(longChapter(true));
  const reader = book.layout(480, 800, 24, 30, 6, 1);
  const first = reader.content;
  assert.throws(() => reader.index_more(10000), /archive/);
  assert.equal(reader.content, first);
  assert.ok(reader.go_to_chapter(2));
  reader.free();
  book.free();
});

test('browser cache is opt-in, reusable after reload and separate from progress', () => {
  const entries = new Map();
  const storage = {
    get length() { return entries.size; },
    key: i => [...entries.keys()][i],
    getItem: key => entries.get(key) ?? null,
    setItem: (key, value) => entries.set(key, value),
    removeItem: key => entries.delete(key),
  };
  const bytes = longChapter();
  const cache = new EpubCache(storage);
  const book = new EpubBook(bytes, undefined, cache);
  const first = book.layout(480, 800, 24, 30, 6, 1);
  const count = first.index_more(10000);
  assert.ok(count > 100);
  assert.equal(entries.size, 0);
  cache.persistent = true;
  assert.ok(entries.size > 20 && entries.size <= 273);
  assert.ok(first.go_to_page(count - 9));
  const page = first.page;
  const text = first.content;
  const pixels = first.render();
  first.save_progress(storage);
  first.free();
  book.free();

  // Simulate reopening a cache written before the app rename.
  for (const [key, value] of [...entries]) {
    if (key === 'sinopia:keep-epub-text' || key.startsWith('sinopia:epub-cache:')) {
      entries.set(key.replace('sinopia:', 'rustle:'), value);
      entries.delete(key);
    }
  }
  const reopened = new EpubBook(bytes, undefined, new EpubCache(storage));
  const [index, anchor] = reopened.saved_position(storage);
  const next = reopened.layout(480, 800, 24, 30, 6, index);
  assert.equal(next.index_more(0), count);
  assert.equal(next.page_at(anchor), page);
  assert.ok(next.go_to_page(page));
  assert.equal(next.content, text);
  assert.deepEqual(next.render(), pixels);
  assert.ok(next.turn(false));
  assert.ok(next.turn(true));
  assert.equal(next.content, text);
  next.free();
  // Both choices affect wrapping. Neither can inherit the Serif page index.
  for (const [face, margin] of [['sans', 30], ['serif', 48]]) {
    const reflow = reopened.layout(480, 800, 24, margin, 6, index, face);
    assert.equal(reflow.index_more(0), undefined);
    reflow.free();
  }
  const changed = reopened.layout(480, 800, 32, 30, 6, index);
  assert.equal(changed.index_more(0), undefined);
  assert.ok(changed.index_more(10000) > count);
  changed.free();
  reopened.free();

  cache.persistent = false;
  assert.equal(entries.size, 1);
  assert.match([...entries.keys()][0], /^sinopia:progress:/);
});

test('a blocked or corrupt cache does not break streaming or bypass chapter limits', () => {
  const bytes = longChapter();
  const broken = {
    read() { throw Error('read denied'); },
    write() { throw Error('quota'); },
  };
  const blocked = new EpubBook(bytes, undefined, broken);
  const reader = blocked.layout(480, 800, 24, 30, 6, 1);
  const count = reader.index_more(10000);
  assert.ok(reader.go_to_page(count));
  const end = reader.content;
  reader.free();
  blocked.free();

  const cache = new EpubCache();
  const book = new EpubBook(bytes, undefined, cache);
  const warm = book.layout(480, 800, 24, 30, 6, 1);
  assert.equal(warm.index_more(10000), count);
  warm.free();
  book.free();
  const limited = new EpubBook(bytes, 1000, cache);
  assert.throws(() => limited.layout(480, 800, 24, 30, 6, 1), /limits/);
  limited.free();

  const damaged = new EpubBook(bytes, undefined, {
    read(slot) {
      const record = cache.read(slot);
      if (record) record[0] ^= 1;
      return record;
    },
    write() {},
  });
  const fallback = damaged.layout(480, 800, 24, 30, 6, 1);
  assert.equal(fallback.index_more(0), undefined);
  assert.equal(fallback.index_more(10000), count);
  assert.ok(fallback.go_to_page(count));
  assert.equal(fallback.content, end);
  fallback.free();
  damaged.free();
});

function effects(reader) {
  return [reader.event, reader.needs_refresh, reader.should_save_position];
}

test('shared page turn trace', () => {
  const text = readFileSync('examples/the-tide-clock.txt', 'utf8');
  const reader = new Reader(text, 480, 800, 24, 30, 6, 0);
  const trace = readFileSync('tests/conformance/page-turns.txt', 'utf8');
  for (const row of trace.trim().split(/\r?\n/)) {
    const [action, offset, effect] = row.split(/\s+/);
    assert.ok(['previous', 'next'].includes(action), row);
    assert.ok(['turn', 'idle'].includes(effect), row);
    const moved = effect === 'turn';
    assert.equal(reader.turn(action === 'next'), moved, row);
    assert.equal(reader.start, Number(offset), row);
    assert.deepEqual(effects(reader), [moved ? 'Turn' : undefined, moved, moved], row);
    const writes = [];
    if (reader.should_save_position) {
      reader.save_progress({ setItem: (_, value) => writes.push(value) });
    }
    assert.deepEqual(writes, moved ? ['1:-:' + offset] : [], row);
  }
  reader.free();
});

// In OPS/text/part 2.xhtml, join the heading and paragraphs with blank
// lines. Count UTF-8 bytes, including the curly quotes before this phrase.
function checkStreetAnchor(reader, expected) {
  assert.equal(reader.chapter, 1);
  const offset = Buffer.from(reader.content).indexOf('seventy feet above the street.');
  assert.notEqual(offset, -1);
  assert.equal(reader.start + offset, expected);
}

test('portrait EPUB saves fixed source locations and resumes silently after reflow', () => {
  const bytes = readFileSync('examples/the-tide-clock.epub');
  const book = new EpubBook(bytes);
  const reader = book.layout(480, 800, 25, 31, 6, 0, 'serif');
  const key = 'sinopia:progress:9ad7e5a436520384';
  const writes = [];
  const storage = {
    setItem(name, value) { assert.equal(name, key); writes.push(value); },
    getItem: name => name === key ? writes.at(-1) : null,
  };
  const none = [undefined, false, false];
  assert.deepEqual([reader.chapter, reader.start], [0, 0]);
  assert.deepEqual(effects(reader), none);
  assert.equal(reader.turn(false), false);
  assert.deepEqual(effects(reader), none);
  assert.ok(reader.turn(true));
  assert.deepEqual([reader.chapter, reader.start], [1, 0]);
  assert.ok(reader.content.startsWith('The Green Buoy\n\n“Dad,” she called down the stairs.'));
  assert.deepEqual(effects(reader), ['Turn', true, true]);
  reader.save_progress(storage);
  assert.deepEqual(writes, ['2:1:0']);
  assert.equal(reader.index_more(1), 2);
  assert.ok(reader.go_to_page(2));
  assert.equal(reader.start, 774);
  checkStreetAnchor(reader, 774);
  assert.deepEqual(effects(reader), ['Jump', true, true]);
  reader.save_progress(storage);
  assert.deepEqual(writes, ['2:1:0', '2:1:774']);
  assert.equal(reader.go_to_page(2), false);
  assert.deepEqual(effects(reader), none);
  reader.free();

  const larger = book.layout(480, 800, 27, 33, 6, 1, 'serif');
  assert.equal(larger.restore_anchor(774), undefined);
  assert.equal(larger.index_more(0), undefined);
  assert.equal(larger.page_at(774), undefined);
  assert.equal(larger.index_more(1), 2);
  assert.equal(larger.restore_anchor(774), true);
  assert.deepEqual(effects(larger), none);
  larger.reflowed();
  assert.deepEqual(effects(larger), ['Reflow', true, false]);
  assert.equal(larger.start, 650);
  checkStreetAnchor(larger, 774);
  // Negative control: a valid byte on the very same page is still wrong.
  assert.ok(larger.valid_start(775));
  assert.throws(() => checkStreetAnchor(larger, 775),
    { code: 'ERR_ASSERTION', actual: 774, expected: 775 });
  larger.free();
  book.free();

  const reopened = new EpubBook(bytes);
  const [chapter, anchor] = reopened.saved_position(storage);
  assert.deepEqual([chapter, anchor], [1, 774]);
  const resumed = reopened.layout(480, 800, 27, 33, 6, chapter, 'serif');
  resumed.index_more(1);
  assert.ok(resumed.restore_anchor(anchor));
  checkStreetAnchor(resumed, anchor);
  assert.deepEqual(effects(resumed), none);
  assert.deepEqual(writes, ['2:1:0', '2:1:774']);
  assert.equal(resumed.restore_anchor(999999), false);
  assert.deepEqual(effects(resumed), none);
  assert.ok(resumed.go_to_chapter(2));
  assert.deepEqual(effects(resumed), ['Jump', true, true]);
  assert.throws(() => resumed.go_to_chapter(3), /range/);
  assert.deepEqual(effects(resumed), none);
  assert.equal(resumed.chapter, 2);
  resumed.free();
  reopened.free();
});

test('one-page budgets advance only the index and leave an explicit save usable', () => {
  const reader = new Reader('Été.\n'.repeat(10000), 120, 100, 20, 4, 3, 0);
  const first = reader.content;
  const end = Buffer.byteLength(first);
  assert.equal(reader.index_more(0), undefined);
  assert.equal(reader.page_at(end), undefined);
  assert.equal(reader.index_more(1), undefined);
  assert.equal(reader.page_at(end), 2);
  assert.equal(reader.go_to_page(3), false);
  assert.equal(reader.content, first);
  assert.equal(reader.restore_anchor(1), false); // inside É
  assert.deepEqual(effects(reader), [undefined, false, false]);
  const writes = [];
  reader.save_progress({ setItem: (_, value) => writes.push(value) });
  assert.deepEqual(writes, ['1:-:0']);
  reader.free();
});

// Exercise the staged browser entry point with real bindings. Keep cancelled
// timers callable to simulate callbacks that have already left the timer queue.
test('browser cancels stale restore and chapter work, paints before saving and tolerates denied writes', async t => {
  const bytes = longChapter();
  const book = new EpubBook(bytes);
  const seed = book.layout(480, 800, 44, 2, 17, 1);
  seed.index_more(50);
  assert.ok(seed.go_to_page(45));
  const anchor = seed.start;
  seed.free();
  book.free();

  const trace = [];
  const storage = {
    getItem: key => key.startsWith('sinopia:progress:') ? '2:1:' + anchor : null,
    setItem(key, value) {
      if (key.startsWith('sinopia:progress:')) trace.push(value);
      throw Error('denied');
    },
  };
  const elements = new Map();
  function element(id) {
    if (!elements.has(id)) elements.set(id, {
      ownerDocument: globalThis.document,
      classList: { add() {} },
      closest: () => element('tools'),
      append() {},
      prepend() {},
      style: { setProperty() {} },
      setAttribute(name, value) { this[name] = value; },
    });
    return elements.get(id);
  }
  const viewport = element('viewport');
  element('settings').hidden = true;
  Object.assign(viewport, { clientWidth: 240, clientHeight: 400 });
  element('spacing').value = '0.39';
  element('frontispiece').offsetHeight = 0;
  const chapters = element('chapters');
  Object.assign(chapters, { replaceChildren() {}, add() {}, selectedOptions: [{}] });
  element('canvas').getContext = () => ({
    createImageData: (w, h) => ({ data: new Uint8ClampedArray(w * h * 4) }),
    putImageData: () => trace.push('paint'),
  });
  let resize;
  const globals = {
    document: {
      getElementById: element, querySelector: element, addEventListener() {},
      createElement: () => element(Symbol()), documentElement: { dataset: {} },
    },
    window: { localStorage: storage, addEventListener() {} },
    localStorage: storage,
    indexedDB: undefined,
    location: { search: '?sample=epub' },
    Option: class {},
    ResizeObserver: class { constructor(fn) { resize = fn; } observe() {} },
    matchMedia: () => ({ matches: false }),
    getComputedStyle: () => ({ color: 'rgb(0, 0, 0)' }),
  };
  for (const [key, value] of Object.entries(globals)) {
    const old = Object.getOwnPropertyDescriptor(globalThis, key);
    t.after(() => {
      if (old) Object.defineProperty(globalThis, key, old);
      else delete globalThis[key];
    });
    Object.defineProperty(globalThis, key, { configurable: true, value });
  }
  t.mock.method(globalThis, 'fetch', async () => new Response(bytes));
  const timers = new Map();
  t.mock.method(globalThis, 'setTimeout', (fn, delay) => {
    timers.set(fn, delay);
    return fn;
  });
  t.mock.method(globalThis, 'clearTimeout', fn => timers.delete(fn));
  t.mock.method(performance, 'now', () => 0);
  const index = t.mock.method(Reader.prototype, 'index_more');
  const render = t.mock.method(Reader.prototype, 'render_links');
  function pending(delay = 0) {
    return [...timers].find(([, ms]) => ms === delay)?.[0];
  }
  function run(delay) {
    const fn = pending(delay);
    assert.ok(fn);
    timers.delete(fn);
    fn();
  }
  function stale(fn) {
    assert.ok(fn && !timers.has(fn));
    const calls = index.mock.callCount();
    fn();
    assert.equal(index.mock.callCount(), calls);
  }

  await import(pathToFileURL(resolve(out, 'reader.js')));
  assert.equal(element('status').textContent, 'Finding your place…');
  assert.equal(element('export-position').disabled, true);
  assert.equal(element('import-position').disabled, true);
  const exporting = t.mock.method(Reader.prototype, 'export_position');
  element('export-position').onclick();
  assert.equal(exporting.mock.callCount(), 0);
  assert.equal(element('progress').disabled, true);
  run();
  assert.deepEqual(index.mock.calls.map(call => call.arguments[0]), [0, ...Array(8).fill(1)]);
  const oldLayout = pending();
  viewport.clientWidth = 200;
  resize();
  run(100);
  stale(oldLayout);
  assert.deepEqual(trace, []);
  for (let i = 0; i < 50 && !trace.length; i++) run();
  assert.deepEqual(trace, ['paint']);
  assert.equal(element('export-position').disabled, false);
  assert.equal(element('import-position').disabled, false);
  const reader = render.mock.calls[0].this;
  assert.equal(reader.event, 'Reflow');
  assert.ok(reader.start <= anchor && reader.start + Buffer.byteLength(reader.content) > anchor);
  assert.equal(element('content').textContent, reader.content);
  assert.equal(element('progress')['aria-valuetext'], element('number').textContent);

  element('forward').onclick();
  assert.equal(reader.event, 'Turn');
  assert.deepEqual(trace, ['paint', 'paint', '2:1:' + reader.start]);
  assert.match(element('error').textContent, /storage is unavailable/);
  const oldChapter = pending();
  chapters.selectedIndex = 2;
  chapters.onchange({ target: chapters });
  stale(oldChapter);
  assert.equal(reader.event, 'Jump');
  assert.deepEqual(trace.slice(-2), ['paint', '2:2:0']);
  chapters.onchange({ target: chapters });
  assert.equal(trace.length, 5);
  while (pending()) run();
  const slider = element('progress');
  assert.equal(slider.disabled, false);
  slider.valueAsNumber = 2;
  slider.oninput();
  assert.equal(reader.page, 2);
  assert.equal(reader.event, 'Jump');
  assert.deepEqual(trace.slice(-2), ['paint', '2:2:' + reader.start]);
  assert.equal(element('content').textContent, reader.content);
  reader.free();
});

test('WASM resolves framebuffer gestures without navigating or recording a turn', () => {
  const reader = new Reader('A quiet harbour.\n'.repeat(100), 480, 800, 24, 30, 6, 0);
  const at = (x, y, ms = 40, end = [x, y], far = end) =>
    reader.page_action(new Uint16Array([x, y, ...far, ...end]), ms);
  assert.equal(at(159, 100), 'previous');
  assert.equal(at(160, 199), 'tools');
  assert.equal(at(160, 200), 'typography');
  assert.equal(at(319, 600), 'library');
  assert.equal(at(320, 600), 'next');
  assert.equal(at(120, 180, 499, [128, 184]), 'previous');
  assert.equal(at(120, 180, 500, [128, 184]), 'lookup');
  assert.equal(at(120, 180, 500, [120, 180], [170, 180]), undefined);
  assert.equal(at(120, 180, 40, [120, 180], [133, 180]), undefined);
  assert.equal(at(240, 400, 75, [48, 410]), 'next');
  assert.equal(at(240, 400, 75, [432, 390]), 'previous');
  for (const end of [[480, 400], [240, 800], [160, 315], [245, 650]]) {
    assert.equal(at(240, 400, 75, end), undefined);
  }
  assert.equal(reader.word_at(5, 5), undefined);
  assert.equal(reader.event, undefined);
  assert.equal(reader.should_save_position, false);
  assert.equal(reader.start, 0);
  reader.free();
});

test('WASM word hit testing follows the rendered EPUB layout and text heading inset', () => {
  const book = new EpubBook(readFileSync('examples/the-tide-clock.epub'));
  const serif = book.layout(480, 800, 24, 30, 6);
  const sans = book.layout(480, 800, 30, 48, 7, 0, 'sans');
  assert.equal(serif.word_at(130, 55), 'Harbour');
  assert.equal(serif.word_at(270, 82), 'morning');
  assert.equal(sans.word_at(270, 98), undefined);
  assert.equal(sans.word_at(270, 115), 'on');
  assert.equal(sans.event, undefined);
  const plain = new Reader('A café on the shore', 480, 800, 24, 30, 6, 40);
  assert.equal(plain.word_at(80, 45), undefined);
  assert.equal(plain.word_at(80, 80), 'café');
  for (const item of [serif, sans, plain, book]) item.free();
});

test('WASM justification changes the paint of both formats without changing page boundaries', () => {
  const book = new EpubBook(readFileSync('examples/the-tide-clock.epub'));
  const text = readFileSync('examples/the-tide-clock.txt', 'utf8');
  for (const layout of [
    prefs => book.layout(480, 800, 24, 30, 6, 0, 'serif', prefs),
    prefs => new Reader(text, 480, 800, 24, 30, 6, 0, 'serif', prefs),
  ]) {
    const baseline = layout();
    const inherited = layout({});
    const justified = layout({ justify: true });
    const pixels = baseline.render();
    assert.deepEqual(inherited.render(), pixels);
    assert.ok(!Buffer.from(justified.render()).equals(pixels));
    assert.equal(justified.content, baseline.content);
    assert.equal(justified.index_more(100), baseline.index_more(100));
    for (const reader of [baseline, inherited, justified]) reader.free();
  }
  book.free();
});
