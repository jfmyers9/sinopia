import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const glue = file => import(pathToFileURL(resolve(out, file)));
const { initSync, Reader, EpubBook, ReadingStatistics, SavedStatistics } = await glue('sinopia_web.js');
initSync({ module: readFileSync(resolve(out, 'sinopia_web_bg.wasm')) });
const text = readFileSync('examples/the-tide-clock.txt', 'utf8');
const openText = (source = text) => new Reader(source, 480, 800, 24, 30, 6, 0);

test('WASM checkpoints one cumulative session and reopens without replaying elapsed time', () => {
  const reader = openText();
  const stats = new ReadingStatistics(reader, '', undefined);
  assert.equal(stats.checkpoint(), undefined);
  assert.equal(reader.turn(false), false);
  stats.navigate(reader, 'Turn', 1000, undefined);
  assert.ok(reader.turn(true));
  stats.navigate(reader, reader.event, 2000, 0);
  stats.navigate(reader, reader.event, 2000, 0);
  assert.ok(reader.go_to_page(1));
  stats.navigate(reader, reader.event, 3000, 0);
  reader.free();
  stats.lifecycle('Hidden', 5000, 0);
  const early = stats.checkpoint();
  stats.lifecycle('Shown', 50000, 1);
  stats.lifecycle('Close', 53000, 1);
  assert.deepEqual([...stats.summary(1)], [1, 1, 8000, 2000, 3000, 3000, 0, 0, 0, 0, 0]);
  const final = stats.checkpoint();
  stats.free();

  const next = openText();
  const resumed = new ReadingStatistics(next, early + final + final, 1);
  assert.deepEqual([...resumed.summary()], [1, 1, 8000, 2000]);
  resumed.lifecycle('Close', 1000, 1);
  assert.deepEqual([...resumed.summary()], [2, 1, 9000, 2000]);
  resumed.free();
  next.free();
});

test('WASM bounds per-book records, rejects oversized input and skips damaged or foreign entries', () => {
  const reader = openText();
  let stored = '';
  for (let i = 0; i < 70; i++) {
    const stats = new ReadingStatistics(reader, stored, 0);
    stats.lifecycle('Close', 1000, 0);
    stored = stats.checkpoint();
    stats.free();
  }
  const records = stored.trimEnd().split('\n');
  assert.equal(records.length, 64);
  const stats = new ReadingStatistics(reader, stored, 0);
  assert.deepEqual([...stats.summary()], [64, 0, 64000, 0]);
  const saved = new SavedStatistics(0);
  assert.equal(saved.push(reader.book_id, stored + 'bad\n'), false);
  assert.equal(saved.push(reader.book_id, 'x'.repeat(ReadingStatistics.max_length() + 1)), false);
  assert.ok(saved.push(reader.book_id, stored));
  assert.equal(saved.books, 1);
  assert.deepEqual([...saved.summary()], [64, 0, 64000, 0, 64000, 0, 0, 0, 0, 0, 0]);
  saved.free();
  stats.free();
  const damaged = new ReadingStatistics(reader, 'bad\n' + records.at(-1) + '\n', 0);
  assert.ok(damaged.damaged);
  assert.deepEqual([...damaged.summary()], [1, 0, 1000, 0]);
  damaged.free();
  assert.throws(() => new ReadingStatistics(reader, stored + 'bad\n', 0), /Too many/);
  assert.throws(() => new ReadingStatistics(reader, 'x'.repeat(ReadingStatistics.max_length() + 1), 0), /size limit/);
  const other = openText(text + ' Revision');
  const empty = new ReadingStatistics(other, stored, 0);
  assert.ok(empty.damaged);
  empty.navigate(reader, 'Jump', 5000, 0);
  assert.deepEqual([...empty.summary()], [0, 0, 0, 0]);
  empty.free();
  other.free();
  reader.free();
});

test('WASM saved overview validates identity, merges checkpoints and weights sessions across dates', () => {
  function checkpoint(reader, day, ms, prior = '') {
    const stats = new ReadingStatistics(reader, prior, day);
    stats.lifecycle('Close', ms, day);
    const data = stats.checkpoint();
    stats.free();
    return data;
  }
  const one = openText();
  const two = openText(text + ' Another book');
  const first = checkpoint(one, 10, 2000);
  const both = checkpoint(one, undefined, 5000, first);
  const second = checkpoint(two, 9, 9001);
  const saved = new SavedStatistics(10);
  assert.equal(saved.average_session_ms(), undefined);
  assert.equal(saved.push(one.book_id.toUpperCase(), both), false);
  assert.equal(saved.push(one.book_id, second), false);
  assert.equal(saved.books, 0);
  assert.equal(saved.push(one.book_id, 'bad\n' + first + both), false);
  assert.ok(saved.push(two.book_id, second));
  assert.equal(saved.books, 2);
  assert.equal(saved.average_session_ms(), 5333);
  assert.deepEqual([...saved.summary()], [3, 0, 16001, 5000, 2000, 9001, 0, 0, 0, 0, 0]);
  saved.free();
  const noDate = new SavedStatistics(undefined);
  assert.ok(noDate.push(one.book_id, both));
  assert.deepEqual([...noDate.summary()], [2, 0, 7000, 5000]);
  noDate.free();
  one.free();
  two.free();
});

const { createStatistics } = await glue('statistics.mjs');

// The host's only seams are a synchronous clock, storage and a dialog body.
// All navigation, clocks inside the session and codecs use the built WASM.
class Element {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.style = {};
    this.ownerDocument = { createElement: tag => new Element(tag) };
  }
  append(...children) { this.children.push(...children); }
  replaceChildren(...children) { this.children = children; }
  setAttribute(key, value) { this[key] = value; }
  focus() { this.focused = true; }
  all(tag) {
    return this.children.flatMap(child => child.tag === tag ? [child] : child.all(tag));
  }
}

function browser(t) {
  const values = new Map();
  const warnings = [];
  const root = new Element('div');
  const storage = {
    get length() { return values.size; },
    key: index => [...values.keys()][index],
    getItem: key => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
  };
  function mock(name, descriptor) {
    const original = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, ...descriptor });
    t.after(() => original ? Object.defineProperty(globalThis, name, original) : delete globalThis[name]);
  }
  const env = {
    root, storage, values, warnings,
    wall: new Date(2026, 4, 15, 12).getTime(),
    tick: 0,
    advance(ms) { this.tick += ms; this.wall += ms; },
    start: () => createStatistics({ root, notify: message => warnings.push(message) }),
    select: name => root.all('button').find(button => button.textContent === name).onclick(),
    totals(stats) {
      stats?.show();
      return Object.fromEntries(root.all('dt').map((label, i) => [label.textContent, String(root.all('dd')[i].textContent)]));
    },
  };
  mock('localStorage', { get: () => {
    if (env.denied) throw new Error('Denied');
    return storage;
  } });
  t.mock.method(performance, 'now', () => env.tick);
  t.mock.method(Date, 'now', () => env.wall);
  return env;
}

test('one EPUB session spans a freed reader, reflow, obscured time, turns and reload', t => {
  const b = browser(t);
  const stats = b.start();
  stats.show();
  assert.match(b.root.all('p')[0].textContent, /Open a book/);
  const epub = new EpubBook(readFileSync('examples/the-tide-clock.epub'));
  const first = epub.layout(480, 800, 24, 30, 6);
  stats.open(first);
  b.advance(5000);
  assert.ok(first.turn(true));
  stats.event(first, first.event);
  stats.event(first, first.event);
  assert.equal(b.values.size, 1);
  const chapter = first.chapter;
  const anchor = first.start;
  b.advance(2000);
  stats.visible(false);
  const paused = [...b.values.values()][0];
  first.free();
  b.advance(40000);
  stats.visible(false);
  const replacement = epub.layout(320, 400, 29, 10, 6, chapter);
  replacement.index_more(100);
  assert.equal(replacement.restore_anchor(anchor), true);
  replacement.reflowed();
  stats.event(replacement, 'Reflow');
  assert.equal([...b.values.values()][0], paused);
  assert.equal(b.totals(stats)['Active time'], '7s');
  stats.visible(true);
  b.advance(3000);
  stats.visible(true);
  assert.ok(replacement.go_to_chapter(0));
  stats.event(replacement, replacement.event);
  b.advance(2000);
  stats.visible(false);
  assert.deepEqual(b.totals(stats), {
    'Active time': '12s', 'Page turns': '1', Sessions: '1', 'Average session': '12s', Today: '12s', Undated: '0s',
  });
  assert.equal(b.root.all('li').length, 7);
  assert.equal(b.root.all('time')[0].dateTime, '2026-05-15');
  assert.equal(b.root.all('time')[6].dateTime, '2026-05-09');
  b.advance(500000);
  stats.close();
  stats.close();
  const next = b.start();
  next.open(replacement);
  assert.equal(b.totals(next).Sessions, '1');
  b.advance(4000);
  replacement.free();
  epub.free();
  next.close();
  const restored = epubStats(b);
  assert.deepEqual(restored, [2, 1, 16000, 0]);
  assert.deepEqual(b.warnings, []);
});

function epubStats(b) {
  const epub = new EpubBook(readFileSync('examples/the-tide-clock.epub'));
  const reader = epub.layout(480, 800, 24, 30, 6);
  const stats = new ReadingStatistics(reader, [...b.values.values()][0], 0);
  const result = [...stats.summary()];
  stats.free();
  reader.free();
  epub.free();
  return result;
}

test('startup preview earns nothing until deliberate navigation, even after visibility changes', t => {
  const b = browser(t);
  const stats = b.start();
  const reader = openText();
  stats.open(reader, true);
  b.advance(120000);
  reader.reflowed();
  stats.event(reader, reader.event);
  stats.visible(false);
  stats.visible(true);
  b.advance(120000);
  assert.equal(reader.turn(false), false);
  stats.event(reader, 'Turn');
  assert.equal(b.totals(stats).Sessions, '0');
  assert.equal(b.values.size, 0);
  assert.ok(reader.turn(true));
  stats.event(reader, reader.event);
  b.advance(4000);
  stats.visible(false);
  assert.equal(b.totals(stats)['Page turns'], '1');
  assert.equal(b.totals(stats)['Active time'], '4s');
  stats.close();
  stats.visible(true);
  stats.open(reader, false);
  b.advance(3000);
  assert.equal(b.totals(stats)['Active time'], '7s');
  assert.equal(b.totals(stats).Sessions, '2');
  stats.close();
  reader.free();
});

test('opening the previewed book explicitly discards the dormant interval', t => {
  const b = browser(t);
  const stats = b.start();
  const reader = openText();
  stats.open(reader, true);
  b.advance(600000);
  stats.open(reader, false);
  assert.equal(b.values.size, 0);
  b.advance(3000);
  stats.open(reader);
  assert.equal(b.totals(stats)['Active time'], '3s');
  assert.equal(b.totals(stats).Sessions, '1');
  stats.close();
  reader.free();
});

test('the idle cap crosses local midnight once, and an unavailable clock stays undated', t => {
  const b = browser(t);
  b.wall = new Date(2026, 0, 1).getTime() - 60000;
  const stats = b.start();
  const reader = openText();
  stats.open(reader);
  b.advance(2 * 86400000);
  stats.visible(false);
  assert.equal(b.totals(stats)['Active time'], '5m 0s');
  assert.deepEqual(b.root.all('strong').map(row => row.textContent), ['0s', '4m 0s', '1m 0s', '0s', '0s', '0s', '0s']);
  b.wall = NaN;
  stats.visible(true);
  b.advance(2000);
  stats.visible(false);
  const totals = b.totals(stats);
  assert.equal(totals.Undated, '2s');
  assert.equal(totals.Today, 'Unavailable');
  assert.equal(b.root.all('li').length, 0);
  stats.close();
  reader.free();
});

test('denied storage preserves per-book summaries in memory and never blocks turns', t => {
  const b = browser(t);
  b.denied = true;
  const stats = b.start();
  const one = openText();
  const two = openText(text + ' Different');
  stats.open(one);
  b.advance(2000);
  assert.ok(one.turn(true));
  stats.event(one, one.event);
  stats.open(two);
  b.advance(5000);
  assert.equal(b.totals(stats)['Page turns'], '0');
  stats.close();
  stats.open(one);
  assert.equal(b.totals(stats)['Active time'], '2s');
  assert.match(b.root.all('p')[0].textContent, /memory/);
  stats.close();
  assert.equal(b.warnings.length, 1);
  assert.equal(b.values.size, 0);
  one.free();
  two.free();
});

test('a transient write failure retries the cumulative checkpoint and a newer tab wins', t => {
  const b = browser(t);
  const stats = b.start();
  const reader = openText();
  stats.open(reader);
  const write = b.storage.setItem;
  b.storage.setItem = () => { throw new Error('Full'); };
  b.advance(1000);
  assert.ok(reader.turn(true));
  stats.event(reader, 'Turn');
  assert.equal(b.warnings.length, 1);
  b.storage.setItem = write;
  b.advance(2000);
  stats.visible(false);
  const next = b.start();
  next.open(reader);
  assert.equal(b.totals(next)['Active time'], '3s');
  b.advance(1000);
  next.close();
  const saved = [...b.values.values()][0];
  stats.close();
  assert.equal([...b.values.values()][0], saved);
  const reloaded = b.start();
  reloaded.open(reader);
  assert.equal(b.totals(reloaded)['Active time'], '4s');
  assert.equal(b.totals(reloaded)['Page turns'], '1');
  reloaded.close();
  reader.free();
});

// Drive each scheduled batch explicitly, including callbacks already queued
// when the user switches views or closes the dialog.
function batches(t) {
  const queue = new Set();
  t.mock.method(globalThis, 'setTimeout', fn => { queue.add(fn); return fn; });
  t.mock.method(globalThis, 'clearTimeout', fn => queue.delete(fn));
  return {
    queue,
    step() {
      assert.equal(queue.size, 1);
      const [fn] = queue;
      queue.delete(fn);
      fn();
    },
  };
}

test('Hidden saves once before the dialog, all views then stay read-only and exclude covered time', t => {
  const b = browser(t);
  const tasks = batches(t);
  const stats = b.start();
  const one = openText();
  const two = openText(text + ' Two');
  stats.open(one);
  b.advance(3000);
  stats.open(two);
  b.advance(2000);
  stats.open(one);
  b.advance(4000);
  assert.ok(one.turn(true));
  stats.event(one, 'Turn');
  const writes = t.mock.method(b.storage, 'setItem');
  b.advance(1000);
  stats.visible(false);
  assert.equal(writes.mock.callCount(), 1);
  assert.deepEqual(b.totals(stats), {
    'Active time': '8s', 'Page turns': '1', Sessions: '2', 'Average session': '4s', Today: '8s', Undated: '0s',
  });
  b.select('Session');
  assert.deepEqual(b.totals(), { 'Active time': '5s', 'Page turns': '1' });
  b.select('All books');
  tasks.step();
  b.advance(86400000);
  tasks.step();
  assert.equal(tasks.queue.size, 0);
  assert.deepEqual(b.totals(), {
    Books: '2', 'Active time': '10s', 'Page turns': '1', Sessions: '3', 'Average session': '3s', Today: '10s', Undated: '0s',
  });
  assert.equal(b.root.all('time')[0].dateTime, '2026-05-15');
  assert.equal(b.root.all('strong')[0].textContent, '10s');
  b.select('This book');
  assert.equal(b.totals()['Active time'], '8s');
  stats.dismiss();
  stats.visible(true);
  assert.equal(writes.mock.callCount(), 1);
  b.advance(1000);
  stats.visible(false);
  assert.equal(b.totals(stats)['Active time'], '9s');
  stats.close();
  one.free();
  two.free();
});

test('saved scan bounds enumeration and reads, skips unrelated values and cancels stale batches', t => {
  const b = browser(t);
  const tasks = batches(t);
  const stats = b.start();
  const reader = openText();
  const prefix = 'sinopia:statistics:v1:';
  for (let i = 0; i < 17; i++) b.values.set('progress:' + i, 'ignore');
  stats.open(reader);
  b.advance(2000);
  stats.visible(false);
  const key = prefix + reader.book_id;
  b.values.set(prefix + 'bad', 'corrupt');
  b.values.set(prefix + '1234567890abcdef', 'x'.repeat(ReadingStatistics.max_length() + 1));
  // Simulate enumeration repeating a slot during a concurrent edit.
  const keys = [...b.values.keys(), key];
  Object.defineProperty(b.storage, 'length', { get: () => keys.length });
  const visits = t.mock.method(b.storage, 'key', i => keys[i]);
  const reads = t.mock.method(b.storage, 'getItem');
  const writes = t.mock.method(b.storage, 'setItem');
  stats.show();
  b.select('All books');
  tasks.step();
  assert.equal(visits.mock.callCount(), 16);
  assert.equal(reads.mock.callCount(), 0);
  tasks.step();
  assert.equal(reads.mock.callCount(), 1);
  const [stale] = tasks.queue;
  b.select('Session');
  stale();
  assert.equal(tasks.queue.size, 0);
  assert.equal(reads.mock.callCount(), 1);
  assert.equal(b.totals()['Active time'], '2s');
  b.select('All books');
  tasks.step();
  stats.dismiss();
  assert.equal(tasks.queue.size, 0);
  stats.show();
  b.select('All books');
  for (let i = 0; i < 4; i++) tasks.step();
  assert.equal(tasks.queue.size, 0);
  assert.deepEqual(reads.mock.calls.map(c => c.arguments[0]), [key, key, prefix + '1234567890abcdef']);
  assert.equal(b.totals().Books, '1');
  assert.equal(b.totals()['Active time'], '2s');
  assert.match(b.root.all('p')[0].textContent, /2 entries/);
  assert.equal(writes.mock.callCount(), 0);
  b.select('All books');
  stats.close();
  assert.equal(tasks.queue.size, 0);
  reader.free();
});

test('saved view reports unsaved time, interrupted and denied scans, and can retry without a write', t => {
  const b = browser(t);
  const tasks = batches(t);
  const stats = b.start();
  const reader = openText();
  stats.open(reader);
  b.advance(1000);
  assert.ok(reader.turn(true));
  stats.event(reader, 'Turn');
  const writes = t.mock.method(b.storage, 'setItem', () => { throw new Error('Quota'); });
  b.advance(2000);
  stats.visible(false);
  assert.equal(b.totals(stats)['Active time'], '3s');
  b.select('All books');
  tasks.step();
  assert.equal(b.totals()['Active time'], '1s');
  assert.match(b.root.all('p')[0].textContent, /only in memory/);
  b.values.set('another key', '');
  b.select('All books');
  tasks.step();
  b.values.delete('another key');
  tasks.step();
  assert.match(b.root.all('p').at(-1).textContent, /storage changed/);
  b.denied = true;
  b.select('Retry');
  tasks.step();
  assert.match(b.root.all('p').at(-1).textContent, /unavailable/);
  assert.deepEqual(b.totals(), {});
  b.denied = false;
  b.select('Retry');
  tasks.step();
  assert.equal(b.totals().Books, '1');
  assert.equal(writes.mock.callCount(), 1);
  stats.close();
  reader.free();
});
