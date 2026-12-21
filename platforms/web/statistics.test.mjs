import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const glue = file => import(pathToFileURL(resolve(out, file)));
const { initSync, Reader, EpubBook, ReadingStatistics } = await glue('sinopia_web.js');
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
