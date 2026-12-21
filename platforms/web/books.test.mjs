import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { BookStore } from './public/books.mjs';

const epub = readFileSync(new URL('../../examples/the-tide-clock.epub', import.meta.url));
const tide = {
  id: '9ad7e5a436520384',
  name: 'clock.epub',
  title: 'The Tide Clock',
  file: new File([epub], 'clock.epub', { type: 'application/epub+zip', lastModified: 1234 }),
};

function textBook(n, text = 'Café') {
  const name = n + '.txt';
  return { id: n.toString(16).padStart(16, '0'), name, title: 'Book ' + n, file: new File([text], name) };
}

function useStorage(t, getter) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'indexedDB');
  Object.defineProperty(globalThis, 'indexedDB', { configurable: true, get: getter });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'indexedDB', previous);
    else delete globalThis.indexedDB;
  });
}

// Only the subset used by BookStore. Stage writes until a separate commit
// event so tests can fail a transaction even after all its requests succeed.
function storage(t) {
  const stores = new Map();
  const log = { scopes: [], writes: [], opens: 0, closes: 0 };
  const db = {
    createObjectStore(name) {
      assert.ok(!stores.has(name));
      if (name === 'files' && log.upgradeError) throw log.upgradeError;
      stores.set(name, new Map());
    },
    close() { log.closes++; },
    transaction(scope, mode) {
      log.scopes.push([scope, mode]);
      const writes = [];
      const tx = {
        abort() { tx.aborted = true; },
        objectStore(name) {
          assert.ok(scope.includes(name));
          const store = stores.get(name);
          function stage(key, action) {
            assert.equal(mode, 'readwrite');
            if (name === log.throwOn) throw new DOMException('Cannot clone', 'DataCloneError');
            log.writes.push([name, key]);
            writes.push(action);
          }
          return {
            get(key) {
              const request = {};
              queueMicrotask(() => {
                const value = store.get(key);
                // Node versions differ in how they clone immutable File objects.
                request.result = value instanceof File ? value : structuredClone(value);
                request.onsuccess();
                queueMicrotask(() => {
                  if (tx.aborted || log.commitError) {
                    tx.error = log.commitError;
                    tx.onabort();
                  } else {
                    for (const apply of writes) apply();
                    tx.oncomplete();
                  }
                });
              });
              return request;
            },
            put(value, key) {
              const copy = value instanceof File ? value : structuredClone(value);
              stage(key, () => store.set(key, copy));
            },
            delete(key) { stage(key, () => store.delete(key)); },
          };
        },
      };
      return tx;
    },
  };
  const factory = {
    open() {
      log.opens++;
      const request = { result: db };
      queueMicrotask(() => {
        if (log.openError) {
          request.error = log.openError;
          return request.onerror();
        }
        if (log.blocked) request.onblocked();
        if (!stores.size) {
          request.transaction = { abort() { log.upgradeAborted = true; } };
          request.onupgradeneeded();
          if (log.upgradeAborted) {
            stores.clear();
            request.error = new DOMException('Aborted', 'AbortError');
            return request.onerror();
          }
        }
        request.onsuccess();
      });
      return request;
    },
  };
  useStorage(t, () => factory);
  return log;
}

test('only explicit saves retain books, and a fresh store can reopen the EPUB offline', async t => {
  const log = storage(t);
  const store = new BookStore();
  assert.equal(log.opens, 0);
  assert.deepEqual(await store.list(), []);
  assert.equal(await store.file(tide.id), undefined);
  await store.touch(tide.id);
  await store.remove(tide.id);
  assert.deepEqual(log.writes, []);
  await store.save(tide);
  const reopened = new BookStore();
  const books = await reopened.list();
  assert.deepEqual(books, [{ id: tide.id, name: tide.name, title: tide.title, size: epub.length }]);
  assert.deepEqual(log.scopes.at(-1), [['catalog'], 'readonly']);
  books[0].title = 'Changed by caller';
  assert.equal((await reopened.list())[0].title, tide.title);
  const file = await reopened.file(tide.id);
  assert.ok(file instanceof File);
  assert.equal(file.name, tide.name);
  assert.equal(file.type, tide.file.type);
  assert.equal(file.lastModified, 1234);
  assert.deepEqual(Buffer.from(await file.arrayBuffer()), epub);
  assert.equal(log.opens, log.closes);
});

test('touch and upsert promote one ID, missing touch is inert, removal is isolated', async t => {
  const log = storage(t);
  const store = new BookStore();
  const a = textBook(1);
  const b = textBook(2);
  const ids = async () => (await store.list()).map(book => book.id);
  for (const item of [a, tide, b]) await store.save(item);
  assert.deepEqual(await ids(), [b.id, tide.id, a.id]);
  await store.touch(a.id);
  assert.deepEqual(log.scopes.at(-1), [['catalog'], 'readwrite']);
  const writes = log.writes.length;
  await store.touch(textBook(999).id);
  await store.touch(a.id);
  assert.equal(log.writes.length, writes);
  assert.deepEqual(await ids(), [a.id, b.id, tide.id]);
  await store.save({ ...tide, name: 'renamed.epub', file: new File([epub], 'renamed.epub') });
  assert.deepEqual(await ids(), [tide.id, a.id, b.id]);
  assert.equal((await store.file(tide.id)).name, 'renamed.epub');
  assert.equal((await store.list())[0].name, 'renamed.epub');
  await store.remove(a.id);
  assert.equal(await store.file(a.id), undefined);
  assert.deepEqual(await ids(), [tide.id, b.id]);
  assert.equal(await (await store.file(b.id)).text(), 'Café');
});

test('failed writes and late commit failures leave both stores intact and allow retry', async t => {
  const log = storage(t);
  const store = new BookStore();
  const a = textBook(1);
  await store.save(a);
  await store.save(tide);
  const before = await store.list();
  log.throwOn = 'catalog';
  await assert.rejects(store.save(textBook(1, 'new bytes')), { name: 'DataCloneError' });
  await assert.rejects(store.remove(a.id), { name: 'DataCloneError' });
  log.throwOn = undefined;
  log.commitError = new DOMException('Full', 'QuotaExceededError');
  await assert.rejects(store.save(textBook(2)), { name: 'QuotaExceededError' });
  await assert.rejects(store.touch(a.id), { name: 'QuotaExceededError' });
  await assert.rejects(store.remove(tide.id), { name: 'QuotaExceededError' });
  log.commitError = undefined;
  assert.deepEqual(await store.list(), before);
  assert.equal(await (await store.file(a.id)).text(), 'Café');
  assert.equal(await store.file(textBook(2).id), undefined);
  await store.save(textBook(1, 'new bytes'));
  assert.equal(await (await store.file(a.id)).text(), 'new bytes');
  assert.equal(log.opens, log.closes);
});

test('capacity rejects excess without eviction and counts replacements only once', async t => {
  storage(t);
  const store = new BookStore();
  for (let i = 1; i <= 64; i++) await store.save(textBook(i));
  await assert.rejects(store.save(textBook(65)), { name: 'QuotaExceededError' });
  await store.save(textBook(1, 'replacement'));
  assert.equal((await store.list()).length, 64);
  assert.equal((await store.list())[0].id, textBook(1).id);
  await store.remove(textBook(1).id);
  await store.save(textBook(65));
  assert.equal((await store.list())[0].id, textBook(65).id);
});

test('logical file budget is checked inside the transaction before file writes', async t => {
  const log = storage(t);
  const store = new BookStore();
  // Model large file sizes without allocating the payload in the test process.
  function sized(id, size) {
    const item = textBook(id);
    Object.defineProperty(item.file, 'size', { value: size });
    return item;
  }
  const limit = 256 * 1024 * 1024;
  await store.save(sized(1, limit - 10));
  await store.save(sized(2, 10));
  const writes = log.writes.length;
  await assert.rejects(store.save(sized(2, 11)), { name: 'QuotaExceededError' });
  await assert.rejects(store.save(sized(3, 1)), { name: 'QuotaExceededError' });
  assert.equal(log.writes.length, writes);
  await store.save(sized(1, 5));
  await store.save(sized(3, limit - 15));
  assert.deepEqual((await store.list()).map(book => book.size), [limit - 15, 5, 10]);
});

test('missing or denied IndexedDB rejects asynchronously and is never accessed at construction', async t => {
  let count = 0;
  useStorage(t, () => {
    count++;
    if (count === 1) return undefined;
    throw new DOMException('Denied', 'SecurityError');
  });
  const store = new BookStore();
  assert.equal(count, 0);
  await assert.rejects(store.list(), /unavailable/);
  await assert.rejects(store.save(tide), { name: 'SecurityError' });
  await assert.rejects(store.file(tide.id), { name: 'SecurityError' });
  await assert.rejects(store.touch(tide.id), { name: 'SecurityError' });
  await assert.rejects(store.remove(tide.id), { name: 'SecurityError' });
});

test('blocked upgrades and version errors reject without writes or cached failures', async t => {
  const log = storage(t);
  const store = new BookStore();
  log.openError = new DOMException('Newer database', 'VersionError');
  await assert.rejects(store.list(), { name: 'VersionError' });
  log.openError = undefined;
  log.upgradeError = new DOMException('Upgrade failed', 'QuotaExceededError');
  await assert.rejects(store.save(tide), { name: 'QuotaExceededError' });
  assert.equal(log.upgradeAborted, true);
  log.upgradeError = undefined;
  log.upgradeAborted = false;
  log.blocked = true;
  await assert.rejects(store.save(tide), /blocked/);
  assert.equal(log.upgradeAborted, true);
  log.upgradeAborted = log.blocked = false;
  assert.deepEqual(await store.list(), []);
  log.blocked = true;
  await assert.rejects(store.save(tide), /blocked/);
  assert.equal(log.closes, 2);
  log.blocked = false;
  await store.save(tide);
  assert.equal((await store.list()).length, 1);
});

test('invalid input cannot create or change any record', async t => {
  const log = storage(t);
  const store = new BookStore();
  await assert.rejects(store.save({ ...tide, file: new Blob() }), TypeError);
  await assert.rejects(store.save({ ...tide, title: 'x'.repeat(1025) }), TypeError);
  for (const id of ['', 'not-an-id', '1234567890abcde!', 1234567890123456]) {
    await assert.rejects(store.save({ ...tide, id }), TypeError);
    await assert.rejects(store.file(id), TypeError);
    await assert.rejects(store.touch(id), TypeError);
    await assert.rejects(store.remove(id), TypeError);
  }
  assert.equal(log.opens, 0);
});
