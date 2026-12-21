// Opt-in, origin-local library. Only save() writes a File. This database is
// independent of progress, settings, history and disposable EPUB caches.
//
// Up to 64 books, 256 MiB of file data in total (including any single book),
// and 1,024 UTF-16 code units each for name and title. Browser quota and
// metadata overhead may reduce capacity. Reject excess saves, never evict.
// A single bounded metadata array records most recently saved/touched first.
// list() and touch() never access file bodies. Each other operation accesses
// at most one File, using IndexedDB's structured clone, without a JS byte copy.

const catalog = 'catalog';
const files = 'files';
const recent = 'recent';
const maxBooks = 64;
const maxBytes = 256 * 1024 * 1024;

function bookId(value) {
  if (typeof value !== 'string' || !/^[0-9a-f]{16}$/i.test(value)) {
    throw new TypeError('Expected a 16-digit hexadecimal book ID.');
  }
  return value.toLowerCase();
}

function metadata({ id, name, title, size }) {
  if (typeof name !== 'string' || typeof title !== 'string' ||
      name.length > 1024 || title.length > 1024 ||
      !Number.isSafeInteger(size) || size < 0) {
    throw new TypeError('Invalid saved book metadata.');
  }
  return { id: bookId(id), name, title, size };
}

function checkCapacity(books) {
  if (books.length > maxBooks || books.reduce((total, book) => total + book.size, 0) > maxBytes) {
    throw new DOMException('The library holds up to 64 books or 256 MiB. Remove a book and retry.',
      'QuotaExceededError');
  }
}

// Open lazily per operation. No failed connection is cached. An upgrade
// blocked by another tab can still succeed later, so discard that request.
function openDatabase() {
  return new Promise((resolve, reject) => {
    const factory = globalThis.indexedDB;
    if (!factory) throw new Error('IndexedDB is unavailable.');
    const request = factory.open('sinopia:books', 1);
    let blocked = false;
    request.onblocked = () => {
      blocked = true;
      reject(new Error('Library upgrade blocked. Close other Sinopia tabs and retry.'));
    };
    request.onupgradeneeded = () => {
      if (blocked) return request.transaction.abort();
      try {
        request.result.createObjectStore(catalog);
        request.result.createObjectStore(files);
      } catch (error) {
        request.transaction.abort();
        reject(error);
      }
    };
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const db = request.result;
      if (blocked) return db.close();
      db.onversionchange = () => db.close();
      resolve(db);
    };
  });
}

// Queue all dependent writes synchronously in the initial read callback.
// Overlapping readwrite transactions serialize the read/check/write cycle
// even across tabs. A request's success alone doesn't imply a durable save.
async function transact(stores, mode, key, apply) {
  const db = await openDatabase();
  try {
    return await new Promise((resolve, reject) => {
      const tx = db.transaction(stores, mode);
      let result;
      let failure;
      tx.oncomplete = () => resolve(result);
      tx.onabort = () => reject(failure ?? tx.error ?? new Error('Library transaction aborted.'));
      const request = tx.objectStore(stores[0]).get(key);
      request.onsuccess = () => {
        try {
          result = apply(request.result, tx);
        } catch (error) {
          failure = error;
          tx.abort();
        }
      };
    });
  } finally {
    db.close();
  }
}

function withCatalog(stores, mode, apply) {
  return transact(stores, mode, recent, (data = [], tx) => {
    if (!Array.isArray(data) || data.length > maxBooks) throw new Error('Invalid saved library.');
    const books = Array.from(data, metadata);
    checkCapacity(books);
    return apply(books, tx);
  });
}

export class BookStore {
  list() {
    return withCatalog([catalog], 'readonly', books => books);
  }

  async save({ id, name, title, file }) {
    if (!(file instanceof File)) throw new TypeError('Expected a File.');
    const entry = metadata({ id, name, title, size: file.size });
    return withCatalog([catalog, files], 'readwrite', (books, tx) => {
      const next = [entry, ...books.filter(book => book.id !== entry.id)];
      checkCapacity(next);
      tx.objectStore(files).put(file, entry.id);
      tx.objectStore(catalog).put(next, recent);
    });
  }

  async file(id) {
    return transact([files], 'readonly', bookId(id), file => {
      if (file !== undefined && !(file instanceof File)) throw new Error('Invalid saved file.');
      return file;
    });
  }

  async touch(id) {
    const key = bookId(id);
    return withCatalog([catalog], 'readwrite', (books, tx) => {
      const index = books.findIndex(book => book.id === key);
      if (index <= 0) return;
      books.unshift(...books.splice(index, 1));
      tx.objectStore(catalog).put(books, recent);
    });
  }

  async remove(id) {
    const key = bookId(id);
    return withCatalog([catalog, files], 'readwrite', (books, tx) => {
      const next = books.filter(book => book.id !== key);
      if (next.length === books.length) return;
      tx.objectStore(files).delete(key);
      tx.objectStore(catalog).put(next, recent);
    });
  }
}
