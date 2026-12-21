// The publishing host supplies both the app and the books. A private
// shelf uses numbered files. BookOrbit links have a separate allowlist.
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
  if (!valid) throw new Error('Invalid catalog response.');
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

export async function fetchShelf(signal, book) {
  const origin = shelfOrigin(location.href);
  requireValid(origin);
  if (book) {
    requireValid(Number.isInteger(book.index) && book.index >= 0 && book.index < 64 &&
      Number.isSafeInteger(book.bytes) && book.bytes > 0 && book.bytes <= bookLimit);
  }
  const url = origin + (book ? bookPath(book.index) : '/shelf.json');
  const limit = book ? book.bytes : catalogLimit;
  const bytes = await download(url, signal, limit, { exact: !!book });
  return book ? bytes : parseShelf(bytes);
}

// One bounded buffer per request. Count decoded bytes too, including with
// compression or no length header. Only BookOrbit can supply a Basic header.
const signIn = Symbol('sign in');
const missing = Symbol('missing catalog');
async function download(url, signal, limit, { exact, authorization, types }) {
  const response = await fetch(url, {
    mode: 'same-origin', credentials: 'omit', redirect: 'error',
    cache: 'no-store', referrerPolicy: 'no-referrer', signal,
    ...(authorization && { headers: { Authorization: authorization } }),
  });
  const stream = response.body?.getReader();
  try {
    signal.throwIfAborted();
    requireValid(!response.redirected && response.url === url);
    if (types && response.status === 401) throw signIn;
    if (types && response.status === 404) throw missing;
    requireValid(stream && response.status === 200);
    if (types) requireValid(types.includes(mediaType(response.headers.get('Content-Type'))));
    const length = response.headers.get('Content-Length');
    const encoded = response.headers.has('Content-Encoding');
    if (length !== null) {
      requireValid(/^[0-9]+$/.test(length) && Number(length) <= limit);
      if (exact && !encoded) requireValid(Number(length) === limit);
    }
    const bytes = new Uint8Array(length !== null && !encoded ? Number(length) : limit);
    let offset = 0;
    for (;;) {
      const { value, done } = await stream.read();
      signal.throwIfAborted();
      if (done) break;
      requireValid(value.byteLength <= bytes.length - offset);
      bytes.set(value, offset);
      offset += value.byteLength;
    }
    if (length !== null && !encoded) requireValid(offset === Number(length));
    if (exact) requireValid(offset === limit);
    return bytes.subarray(0, offset);
  } catch (error) {
    stream?.cancel().catch(() => {});
    throw error;
  } finally {
    stream?.releaseLock();
  }
}

const orbitPath = '/api/v1/opds';
const feedLimit = 512 * 1024;
const epubType = 'application/epub+zip';
const atomType = 'application/atom+xml';
const atom = 'http://www.w3.org/2005/Atom';
const sections = new Set([
  'catalog', 'books', 'authors', 'series', 'libraries', 'collections',
  'tags', 'recent', 'newest', 'publishers', 'categories',
]);
const numeric = /^\d{1,20}$/;

function mediaType(value) {
  return value?.split(';')[0].trim().toLowerCase();
}

export function orbitEndpoint(href) {
  let url;
  try { url = new URL(href); } catch { return; }
  if (url.username || url.password) return;
  if (url.protocol === 'https:' || (url.hostname === '127.0.0.1' && url.protocol === 'http:')) {
    return url.origin + orbitPath;
  }
}

// Accept a small subset of BookOrbit routes, never arbitrary same-origin
// targets. Reject ambiguous spellings before URL normalization and permit
// only pagination and file selectors, never a signed URL or token parameter.
export function orbitLink(endpoint, base, href, acquisition) {
  if (!href || href.length > 512 || /[%#@\\\s\p{Cc}]/u.test(href) ||
      href.startsWith('//') || /(^|\/)\.{1,2}(\/|\?|$)/.test(href)) return;
  let url;
  try { url = new URL(href, base); } catch { return; }
  if (url.origin + orbitPath !== endpoint || url.username || url.password) return;
  if (url.pathname !== orbitPath && !url.pathname.startsWith(orbitPath + '/')) return;
  const route = url.pathname.slice(orbitPath.length + 1);
  if (acquisition) {
    if (!/^\d{1,20}\/download$/.test(route)) return;
  } else if (route) {
    const parts = route.replace(/\/$/, '').split('/');
    if (parts.length > 5 || parts.some(part => !sections.has(part) && !numeric.test(part))) return;
  }
  const allowed = acquisition ? ['fileId', 'variant'] : ['page', 'size', 'limit', 'offset'];
  for (const [key, value] of url.searchParams) {
    if (!allowed.includes(key) || url.searchParams.getAll(key).length !== 1) return;
    if (key === 'variant' ? value !== 'original' : !numeric.test(value)) return;
  }
  return url.href;
}

function parseFeed(bytes, endpoint, base) {
  const xml = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  requireValid(!/<!DOCTYPE|<!ENTITY|<\?(?!xml\s)/i.test(xml));
  const doc = new DOMParser().parseFromString(xml, 'application/xml');
  const feed = doc.documentElement;
  requireValid(feed.namespaceURI === atom && feed.localName === 'feed' && !doc.querySelector('parsererror'));
  const walker = doc.createTreeWalker(doc, NodeFilter.SHOW_ELEMENT);
  let count = 0;
  for (let node; (node = walker.nextNode());) {
    requireValid(++count <= 8192 && !node.hasAttributeNS('http://www.w3.org/XML/1998/namespace', 'base'));
  }
  const children = (node, tag) => [...node.children].filter(child =>
    child.namespaceURI === atom && child.localName === tag);
  const label = node => node?.textContent.trim().replace(/\s+/g, ' ').slice(0, 200) || '';
  const title = node => label(children(node, 'title')[0]);
  const rows = [];
  function add(link, name, detail, acquisition = false) {
    const url = orbitLink(endpoint, base, link.getAttribute('href'), acquisition);
    if (!url || !name) return;
    requireValid(rows.length < 256);
    rows.push({ url, title: name, detail, acquisition });
  }
  const navigation = new Map([['next', 'Next page'], ['previous', 'Previous page'], ['up', 'Up one level']]);
  for (const link of children(feed, 'link')) {
    const name = navigation.get(link.getAttribute('rel'));
    if (name) add(link, name, 'Catalog');
  }
  const entries = children(feed, 'entry');
  requireValid(entries.length <= 256);
  for (const entry of entries) {
    const name = title(entry);
    const author = children(entry, 'author')[0];
    const by = author && label(children(author, 'name')[0]);
    for (const link of children(entry, 'link')) {
      const rel = link.getAttribute('rel');
      const type = mediaType(link.getAttribute('type'));
      if (rel === 'subsection' && (!type || type === atomType)) add(link, name, 'Browse section');
      if (type === epubType && /^https?:\/\/opds-spec\.org\/acquisition(?:\/open-access)?$/.test(rel)) {
        const variant = link.getAttribute('title')?.trim().slice(0, 80);
        add(link, name, [by, variant || 'EPUB'].filter(Boolean).join(' · '), true);
      }
    }
  }
  return { title: title(feed) || 'BookOrbit', rows };
}

export async function fetchOrbit(signal, item, authorization) {
  const endpoint = orbitEndpoint(location.href);
  requireValid(endpoint && (!authorization || endpoint.startsWith('https:')));
  const acquisition = item?.acquisition;
  const url = item ? orbitLink(endpoint, endpoint, item.url, acquisition) : endpoint;
  requireValid(url);
  const bytes = await download(url, signal, acquisition ? bookLimit : feedLimit, {
    authorization,
    types: acquisition ? [epubType, 'application/octet-stream'] : [atomType, 'application/xml', 'text/xml'],
  });
  return acquisition ? bytes : parseFeed(bytes, endpoint, url);
}

export function createShelf({ get, openFile, importBook, showLibrary }) {
  const browse = get('shared-shelf');
  const orbit = get('bookorbit');
  const endpoint = orbitEndpoint(location.href);
  const secure = endpoint?.startsWith('https:');
  browse.hidden = !shelfOrigin(location.href);
  const dialog = get('tools');
  const local = get('library-panel');
  const panel = get('shelf-panel');
  const status = get('shelf-status');
  const list = get('shelf-list');
  const cancel = get('shelf-cancel');
  const retry = get('shelf-retry');
  const back = get('shelf-back');
  const controls = get('orbit-controls');
  const setup = get('orbit-setup');
  const account = get('orbit-account');
  const clear = get('orbit-clear');
  const connect = get('orbit-connect');
  const home = get('orbit-home');
  const login = get('orbit-login');
  const user = get('orbit-user');
  const password = get('orbit-password');
  let request, timer, bookOrbit, authorization;

  // Setup stays reachable even when this origin cannot make catalog requests.
  get('orbit-endpoint').hidden = !endpoint;
  get('orbit-address').textContent = endpoint || '';
  connect.hidden = !endpoint;
  if (!endpoint) back.setAttribute('aria-describedby', 'shelf-status orbit-account orbit-offline');
  account.textContent = secure
    ? 'Use the login from BookOrbit Settings → OPDS. Keep KOReader sync credentials separate.'
    : endpoint
      ? 'Local test server · Anonymous access only. Sign-in requires HTTPS.'
      : 'Open Sinopia on the same trusted HTTPS server as BookOrbit. The catalog must be at /api/v1/opds.';

  function stop() {
    clearTimeout(timer);
    request?.abort();
    request = undefined;
    cancel.hidden = true;
    home.disabled = false;
    clear.hidden = !authorization;
    list.removeAttribute('aria-busy');
    for (const button of list.querySelectorAll('button')) button.disabled = false;
  }

  function dismiss() {
    authorization = undefined;
    stop();
    user.value = password.value = '';
    panel.hidden = true;
    list.replaceChildren();
    retry.onclick = null;
  }

  function row(item) {
    const li = document.createElement('li');
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'library-open';
    const title = document.createElement('bdi');
    title.className = 'library-title';
    title.textContent = item.acquisition ? 'Import ' + item.title : item.title;
    const detail = document.createElement('bdi');
    detail.className = 'library-detail';
    if (bookOrbit) {
      detail.textContent = item.detail;
    } else {
      button.setAttribute('aria-label', 'Open ' + item.title);
      detail.textContent = 'EPUB · ' + Math.ceil(item.bytes / 1024).toLocaleString() + ' KiB';
    }
    button.append(title, detail);
    button.onclick = () => load(item);
    li.append(button);
    return li;
  }

  async function load(item) {
    if (bookOrbit && !endpoint) return;
    stop();
    const controller = new AbortController();
    request = controller;
    const { signal } = controller;
    const active = () => request === controller && dialog.open && !panel.hidden;
    const importing = bookOrbit && item?.acquisition;
    status.textContent = bookOrbit
      ? importing ? 'Downloading EPUB…' : 'Loading BookOrbit catalog…'
      : item ? 'Opening shared book…' : 'Loading shared shelf…';
    list.setAttribute('aria-busy', 'true');
    for (const button of list.querySelectorAll('button')) button.disabled = true;
    retry.hidden = setup.hidden = account.hidden = login.hidden = clear.hidden = true;
    user.value = password.value = '';
    home.disabled = true;
    retry.onclick = () => load(item);
    cancel.hidden = false;
    cancel.focus();
    timer = setTimeout(() => controller.abort(), 120_000);
    try {
      const data = bookOrbit ? await fetchOrbit(signal, item, authorization) : await fetchShelf(signal, item);
      if (!active()) return;
      signal.throwIfAborted();
      if (importing) {
        clearTimeout(timer);
        cancel.hidden = true;
        status.textContent = 'Saving to library…';
        const added = await importBook(data, signal);
        if (!active()) return;
        returnToLibrary();
        showLibrary({ imported: added });
      } else if (!bookOrbit && item) {
        // Keep the opaque filename, never the origin or the requested URL.
        const file = new File([data], bookPath(item.index).slice('/books/'.length), { type: epubType });
        const opened = await openFile(file, data, signal);
        if (!active()) return;
        requireValid(opened);
        stop();
        dialog.close();
      } else {
        const focus = document.activeElement === cancel;
        stop();
        const rows = bookOrbit ? data.rows : data;
        list.replaceChildren(...rows.map(row));
        home.hidden = !bookOrbit || !item;
        status.textContent = bookOrbit
          ? data.title + (rows.length ? ' · Choose a section or import an EPUB.' : ' · No supported books or sections.')
          : rows.length + (rows.length === 1 ? ' shared book.' : ' shared books.');
        if (focus) (list.querySelector('button') || (home.hidden ? back : home)).focus();
      }
    } catch (error) {
      if (!active()) return;
      const focus = document.activeElement === cancel || cancel.hidden;
      stop();
      if (bookOrbit && secure && error === signIn) {
        const refused = Boolean(authorization);
        authorization = undefined;
        clear.hidden = true;
        list.replaceChildren();
        home.hidden = !item;
        account.hidden = login.hidden = false;
        status.textContent = (refused ? 'Sign-in failed. ' : '') +
          'Sign in for this visit only. Leaving clears your credentials.';
        if (focus) user.focus();
        return;
      }
      if (bookOrbit) {
        status.textContent = orbitFailure(error, importing, item);
      } else {
        status.textContent = item ? 'Could not open this shared EPUB. Try again or choose another book.'
          : 'Shared shelf unavailable. Check your connection or return to the library.';
      }
      retry.hidden = false;
      if (focus) retry.focus();
    }
  }

  function orbitFailure(error, importing, item) {
    if (error === signIn) return 'Sign-in requires HTTPS. Open this reader on the trusted BookOrbit server.';
    if (importing) return 'Could not import this EPUB. Check the connection, file and available browser storage.';
    if (error === missing && !item) {
      return 'BookOrbit catalog missing. This server must provide /api/v1/opds. Return to your library to read offline.';
    }
    return 'BookOrbit unavailable. Check the connection and retry, or return to your library to read offline.';
  }

  function enter(isOrbit) {
    bookOrbit = isOrbit;
    local.hidden = true;
    panel.hidden = false;
    get('tool-error').hidden = true;
    get('tool-title').textContent = isOrbit ? 'BookOrbit' : 'Shared shelf';
    get('shelf-hint').hidden = isOrbit;
    controls.hidden = !isOrbit;
    setup.hidden = account.hidden = false;
    login.hidden = home.hidden = retry.hidden = true;
    list.setAttribute('aria-label', isOrbit ? 'BookOrbit catalog' : 'Shared books');
    if (!isOrbit) return load();
    status.textContent = endpoint ? '' : 'BookOrbit needs HTTPS. Your local library still works offline.';
    (endpoint ? connect : back).focus();
  }
  browse.onclick = () => enter(false);
  orbit.onclick = () => enter(true);
  clear.onclick = () => {
    dismiss();
    enter(true);
    status.textContent = 'Sign-in cleared. Browse again to start without credentials.';
  };
  connect.onclick = home.onclick = () => load();
  get('orbit-submit').onclick = () => {
    if (!secure || login.hidden) return;
    if (!user.value || /[:\p{Cc}]/u.test(user.value)) {
      status.textContent = 'Enter an OPDS username without a colon.';
      user.focus();
      return;
    }
    if (!password.value || /\p{Cc}/u.test(password.value)) {
      status.textContent = 'Enter your OPDS password.';
      password.focus();
      return;
    }
    const bytes = new TextEncoder().encode(user.value + ':' + password.value);
    user.value = password.value = '';
    authorization = 'Basic ' + btoa(String.fromCharCode(...bytes));
    retry.onclick();
  };
  login.onkeydown = event => {
    if (event.key !== 'Enter' || event.isComposing || event.target === get('orbit-submit')) return;
    // load() moves focus to Cancel. Don't activate that button with the same Enter.
    event.preventDefault();
    get('orbit-submit').click();
  };
  function returnToLibrary() {
    dismiss();
    local.hidden = false;
    get('tool-title').textContent = 'Library';
    (bookOrbit ? orbit : browse).focus();
  }
  back.onclick = returnToLibrary;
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
