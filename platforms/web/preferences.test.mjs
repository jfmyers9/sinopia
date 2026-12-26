import assert from 'node:assert/strict';
import test from 'node:test';
import { Preferences } from './public/preferences.mjs';

const defaults = { size: 19, spacing: '0.39', theme: 'paper', face: 'serif', margin: 2 };
const globalStyle = { ...defaults, size: 22, theme: 'light', face: 'sans', margin: 24, perBook: false };
const compact = { ...defaults, size: 14, spacing: '0.18', perBook: true };
const large = { size: 34, spacing: '0.64', theme: 'night', face: 'sans', margin: 48, perBook: true };

function mockStorage(t) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const records = new Map();
  const storage = {
    getItem: key => records.get(key) ?? null,
    setItem: (key, value) => records.set(key, String(value)),
    removeItem: key => records.delete(key),
  };
  Object.defineProperty(globalThis, 'window', { configurable: true, value: { localStorage: storage } });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'window', previous);
    else delete globalThis.window;
  });
  return { records, storage };
}

test('defaults are independent snapshots and reads leave progress and cache untouched', t => {
  const { records } = mockStorage(t);
  const unrelated = new Map([
    ['sinopia:progress:a', '2:1:417'],
    ['sinopia:keep-epub-text', 'yes'],
    ['sinopia:epub-cache:0', 'data'],
  ]);
  for (const [key, value] of unrelated) records.set(key, value);
  const initial = { ...defaults };
  const prefs = new Preferences(initial);
  initial.size = 32;
  prefs.get('a').theme = 'night';
  assert.deepEqual(prefs.get('a'), { ...defaults, perBook: false });
  assert.deepEqual(records, unrelated);
  assert.equal(prefs.save('a', { ...large, anchor: 0 }), true);
  assert.equal(records.size, unrelated.size + 1);
  const saved = JSON.parse([...records.values()].at(-1));
  assert.deepEqual(saved, { size: 34, spacing: '0.64', theme: 'night', face: 'sans', margin: 48 });
  assert.equal(prefs.reset('a'), true);
  assert.deepEqual(records, unrelated);
});

test('legacy and unknown typography fields retain other settings without rewriting storage', t => {
  const { records } = mockStorage(t);
  const prefs = new Preferences(defaults);
  const old = { size: 23, spacing: '0.64', theme: 'night' };
  const legacy = { ...old, face: 'serif', margin: 2 };
  records.set('sinopia:preferences:v1:global', JSON.stringify(old));
  assert.deepEqual(prefs.get('a'), { ...legacy, perBook: false });
  const key = 'sinopia:preferences:v1:book:a';
  for (const [extra, valid] of [
    [{}, {}],
    [{ face: 'missing', margin: 48 }, { margin: 48 }],
    [{ face: 'sans', margin: '24' }, { face: 'sans' }],
    [{ face: null, margin: 65535 }, {}],
  ]) {
    const raw = JSON.stringify({ ...old, ...extra });
    records.set(key, raw);
    assert.deepEqual(prefs.get('a'), { ...legacy, ...valid, perBook: true });
    assert.equal(records.get(key), raw);
  }
});

test('stable book IDs survive rename and restart, global save clears only the current override', t => {
  mockStorage(t);
  const prefs = new Preferences(defaults);
  const original = { id: 'a', name: 'old.epub' };
  const renamed = { ...original, name: 'new.epub' };
  assert.equal(prefs.save(original.id, compact), true);
  assert.equal(prefs.save('b', large), true);
  const reopened = new Preferences(defaults);
  assert.deepEqual(reopened.get(renamed.id), compact);
  assert.deepEqual(reopened.get('b'), large);
  assert.deepEqual(reopened.get('c'), { ...defaults, perBook: false });
  assert.equal(reopened.save('b', globalStyle), true);

  const restarted = new Preferences(defaults);
  assert.deepEqual(restarted.get('b'), globalStyle);
  assert.deepEqual(restarted.get('c'), globalStyle);
  assert.deepEqual(restarted.get('a'), compact);
  assert.equal(restarted.reset('a'), true);
  assert.deepEqual(new Preferences(defaults).get('a'), globalStyle);
});

test('reset picks up the latest global settings without changing other saved books', t => {
  mockStorage(t);
  const first = new Preferences(defaults);
  const second = new Preferences(defaults);
  first.save('a', compact);
  first.save('b', large);
  second.save('c', globalStyle);
  assert.equal(first.reset('a'), true);
  assert.deepEqual(first.get('a'), globalStyle);
  assert.deepEqual(second.get('b'), large);
  assert.deepEqual(second.get('c'), globalStyle);
});

test('malformed overrides fall back to global, malformed global falls back to defaults', t => {
  const { records } = mockStorage(t);
  const prefs = new Preferences(defaults);
  prefs.save('a', globalStyle);
  prefs.save('a', large);
  const [globalKey, bookKey] = records.keys();
  const malformed = [
    '{', 'null', '[]', '{}', ' '.repeat(256) + JSON.stringify(large),
    ...[{ size: 13 }, { size: 35 }, { size: '22' }, { spacing: 0.39 }, { theme: 'blue' }]
      .map(change => JSON.stringify({ ...large, ...change })),
  ];
  for (const raw of malformed) {
    records.set(bookKey, raw);
    assert.deepEqual(prefs.get('a'), globalStyle);
    assert.equal(records.get(bookKey), raw);
  }
  records.set(globalKey, 'broken');
  assert.deepEqual(prefs.get('a'), { ...defaults, perBook: false });
  assert.equal(prefs.save('a', large), true);
  assert.deepEqual(prefs.get('a'), large);
});

test('invalid saves never replace a valid override', t => {
  const { records } = mockStorage(t);
  const prefs = new Preferences(defaults);
  prefs.save('a', compact);
  const before = new Map(records);
  for (const change of [{ size: NaN }, { size: Infinity }, { spacing: '0.4' },
    { theme: null }, { perBook: 'false' }, { face: 'other' }, { margin: 400 }]) {
    assert.equal(prefs.save('a', { ...large, ...change }), false);
  }
  assert.deepEqual(records, before);
  assert.deepEqual(prefs.get('a'), compact);
});

test('blocked localStorage access keeps global changes, overrides and resets in memory', t => {
  mockStorage(t);
  Object.defineProperty(window, 'localStorage', { get() { throw Error('denied'); } });
  const prefs = new Preferences(defaults);
  assert.deepEqual(prefs.get('a'), { ...defaults, perBook: false });
  assert.equal(prefs.save('a', compact), false);
  assert.equal(prefs.save('b', large), false);
  assert.equal(prefs.save('a', globalStyle), false);
  assert.deepEqual(prefs.get('a'), globalStyle);
  assert.deepEqual(prefs.get('b'), large);
  assert.deepEqual(prefs.get('c'), globalStyle);
  assert.equal(prefs.reset('b'), false);
  assert.deepEqual(prefs.get('b'), globalStyle);
});

test('failed writes and resets mask stale storage until a successful retry', t => {
  const { storage, records } = mockStorage(t);
  const prefs = new Preferences(defaults);
  prefs.save('a', globalStyle);
  prefs.save('a', compact);
  const before = new Map(records);
  const working = { ...storage };
  storage.setItem = () => { throw Error('full'); };
  assert.equal(prefs.save('a', large), false);
  assert.deepEqual(prefs.get('a'), large);
  assert.equal(prefs.save('a', { ...globalStyle, size: 21 }), false);
  assert.deepEqual(prefs.get('a'), { ...globalStyle, size: 21 });
  assert.deepEqual(records, before);
  storage.removeItem = () => { throw Error('read only'); };
  storage.setItem = working.setItem;
  assert.equal(prefs.save('a', globalStyle), false);
  assert.deepEqual(prefs.get('a'), globalStyle);
  assert.deepEqual(new Preferences(defaults).get('a'), compact);
  storage.getItem = () => { throw Error('denied'); };
  assert.deepEqual(prefs.get('a'), globalStyle);
  Object.assign(storage, working);
  assert.equal(prefs.reset('a'), true);
  assert.deepEqual(new Preferences(defaults).get('a'), globalStyle);
  assert.equal(prefs.save('a', large), true);
  assert.deepEqual(new Preferences(defaults).get('a'), large);
});

test('optional layout fields follow scope and survive blocked writes without losing legacy settings', t => {
  const { records, storage } = mockStorage(t);
  const prefs = new Preferences(defaults);
  const layout = {
    left: 2, right: 24, top: 48, bottom: 2, indent: 48, paragraphGap: 12,
    bold: true, hyphenate: true, justify: true,
  };
  const global = { ...globalStyle, ...layout };
  assert.equal(prefs.save('a', global), true);
  assert.equal(prefs.save('b', compact), true);
  const reopened = new Preferences(defaults);
  assert.deepEqual(reopened.get('a'), global);
  assert.deepEqual(reopened.get('b'), compact);
  const key = 'sinopia:preferences:v1:book:b';
  for (const [field, bad] of Object.entries({ left: -1, right: '2', top: null, bottom: 500,
    indent: 100, paragraphGap: 48, bold: 'true', hyphenate: 1, justify: {} })) {
    const broken = { ...layout, ...compact, [field]: bad };
    assert.equal(reopened.save('b', broken), false);
    const raw = JSON.stringify(broken);
    records.set(key, raw);
    delete broken[field];
    assert.deepEqual(reopened.get('b'), broken);
    assert.equal(records.get(key), raw);
  }
  assert.equal(reopened.reset('b'), true);
  storage.setItem = () => { throw Error('quota'); };
  const local = { ...compact, indent: 24, justify: true };
  assert.equal(reopened.save('b', local), false);
  assert.deepEqual(reopened.get('b'), local);
  assert.deepEqual(new Preferences(defaults).get('b'), global);
});
