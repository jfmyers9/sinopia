// The publishing host supplies both the app and the books. Never take an
// origin, credentials or a download URL from the catalog or page query.
const MiB = 1024 * 1024;
const catalogLimit = 64 * 1024;
const bookLimit = 64 * MiB;

export function shelfOrigin(href) {
  let url;
  try { url = new URL(href); } catch { return; }
  if (url.username || url.password) return;
  if (url.hostname === '127.0.0.1' && ['http:', 'https:'].includes(url.protocol)) return url.origin;
  const labels = url.hostname.split('.');
  if (url.protocol === 'https:' && !url.port && labels.length === 4 &&
      labels[2] === 'ts' && labels[3] === 'net' &&
      labels.slice(0, 2).every(label => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label))) {
    return url.origin;
  }
}

function bookPath(index) {
  return '/books/' + String(index + 1).padStart(4, '0') + '.epub';
}

function requireValid(valid) {
  if (!valid) throw new Error('Invalid shared shelf response.');
}

export function parseShelf(bytes) {
  requireValid(bytes.length <= catalogLimit);
  const catalog = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
  requireValid(catalog?.version === 1 && Object.keys(catalog).length === 2 &&
    Array.isArray(catalog.books) && catalog.books.length >= 1 && catalog.books.length <= 64);
  let total = 0;
  const utf8 = new TextEncoder();
  return catalog.books.map((book, index) => {
    requireValid(book && Object.keys(book).length === 3 && book.path === bookPath(index) &&
      typeof book.title === 'string' && book.title.trim() &&
      !/[\p{Cc}\p{Cs}]/u.test(book.title) && utf8.encode(book.title).length <= 200 &&
      Number.isSafeInteger(book.bytes) && book.bytes > 0 && book.bytes <= bookLimit);
    total += book.bytes;
    requireValid(total <= 512 * MiB);
    return { index, title: book.title, bytes: book.bytes };
  });
}

// Allocate one bounded buffer. Content-Length is only an early check. Count
// decoded bytes too, even with compression or no length header.
export async function fetchShelf(signal, book) {
  const origin = shelfOrigin(location.href);
  requireValid(origin);
  if (book) {
    requireValid(Number.isInteger(book.index) && book.index >= 0 && book.index < 64 &&
      Number.isSafeInteger(book.bytes) && book.bytes > 0 && book.bytes <= bookLimit);
  }
  const url = origin + (book ? bookPath(book.index) : '/shelf.json');
  const limit = book ? book.bytes : catalogLimit;
  const response = await fetch(url, {
    mode: 'same-origin', credentials: 'omit', redirect: 'error',
    cache: 'no-store', referrerPolicy: 'no-referrer', signal,
  });
  const stream = response.body?.getReader();
  try {
    signal.throwIfAborted();
    requireValid(stream && response.status === 200 && !response.redirected && response.url === url);
    const length = response.headers.get('Content-Length');
    const encoded = response.headers.has('Content-Encoding');
    if (length !== null) {
      requireValid(/^[0-9]+$/.test(length) && Number(length) <= limit);
      if (book && !encoded) requireValid(Number(length) === limit);
    }
    const bytes = new Uint8Array(limit);
    let offset = 0;
    for (;;) {
      const { value, done } = await stream.read();
      signal.throwIfAborted();
      if (done) break;
      requireValid(value.byteLength <= limit - offset);
      bytes.set(value, offset);
      offset += value.byteLength;
    }
    if (length !== null && !encoded) requireValid(offset === Number(length));
    if (!book) return parseShelf(bytes.subarray(0, offset));
    requireValid(offset === limit);
    return bytes;
  } catch (error) {
    stream?.cancel().catch(() => {});
    throw error;
  } finally {
    stream?.releaseLock();
  }
}

export function createShelf({ get, openFile }) {
  const browse = get('shared-shelf');
  if (!shelfOrigin(location.href)) return;
  browse.hidden = false;
  const dialog = get('tools');
  const local = get('library-panel');
  const panel = get('shelf-panel');
  const status = get('shelf-status');
  const list = get('shelf-list');
  const cancel = get('shelf-cancel');
  const retry = get('shelf-retry');
  const back = get('shelf-back');
  let request, timer;

  function stop() {
    clearTimeout(timer);
    request?.abort();
    request = undefined;
    cancel.hidden = true;
    list.removeAttribute('aria-busy');
    for (const button of list.querySelectorAll('button')) button.disabled = false;
  }

  function dismiss() {
    stop();
    panel.hidden = true;
    list.replaceChildren();
    retry.onclick = null;
  }

  function row(book) {
    const item = document.createElement('li');
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'library-open';
    button.setAttribute('aria-label', 'Open ' + book.title);
    const title = document.createElement('bdi');
    title.className = 'library-title';
    title.textContent = book.title;
    const detail = document.createElement('span');
    detail.className = 'library-detail';
    detail.textContent = 'EPUB · ' + Math.ceil(book.bytes / 1024).toLocaleString() + ' KiB';
    button.append(title, detail);
    button.onclick = () => load(book);
    item.append(button);
    return item;
  }

  async function load(book) {
    stop();
    const controller = new AbortController();
    request = controller;
    const active = () => request === controller && dialog.open && !panel.hidden;
    status.textContent = book ? 'Opening shared book…' : 'Loading shared shelf…';
    list.setAttribute('aria-busy', 'true');
    for (const button of list.querySelectorAll('button')) button.disabled = true;
    retry.hidden = true;
    retry.onclick = () => load(book);
    cancel.hidden = false;
    cancel.focus();
    timer = setTimeout(() => controller.abort(), 120_000);
    try {
      const data = await fetchShelf(controller.signal, book);
      if (!active()) return;
      if (book) {
        // Keep the opaque filename, never the origin or the requested URL.
        const file = new File([data], bookPath(book.index).slice('/books/'.length),
          { type: 'application/epub+zip' });
        const opened = await openFile(file, data, controller.signal);
        if (!active()) return;
        requireValid(opened);
        stop();
        dialog.close();
      } else {
        const focus = document.activeElement === cancel;
        stop();
        list.replaceChildren(...data.map(row));
        status.textContent = data.length + (data.length === 1 ? ' shared book.' : ' shared books.');
        if (focus) list.querySelector('button').focus();
      }
    } catch {
      if (!active()) return;
      const focus = document.activeElement === cancel;
      stop();
      status.textContent = book ? 'Could not open this shared EPUB. Try again or choose another book.'
        : 'Shared shelf unavailable. Check your connection or return to the library.';
      retry.hidden = false;
      if (focus) retry.focus();
    }
  }

  browse.onclick = () => {
    local.hidden = true;
    panel.hidden = false;
    get('tool-error').hidden = true;
    get('tool-title').textContent = 'Shared shelf';
    load();
  };
  back.onclick = () => {
    dismiss();
    local.hidden = false;
    get('tool-title').textContent = 'Library';
    browse.focus();
  };
  cancel.onclick = () => {
    stop();
    status.textContent = 'Cancelled.';
    retry.hidden = false;
    retry.focus();
  };
  list.onkeydown = event => {
    const buttons = [...list.querySelectorAll('button')];
    const index = buttons.indexOf(event.target);
    const next = { ArrowDown: index + 1, ArrowUp: index - 1, Home: 0, End: buttons.length - 1 }[event.key];
    if (index < 0 || next === undefined || event.altKey || event.metaKey || event.ctrlKey) return;
    event.preventDefault();
    buttons[next]?.focus();
  };
  return { dismiss };
}
