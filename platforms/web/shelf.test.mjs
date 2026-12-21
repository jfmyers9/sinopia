import assert from 'node:assert/strict';
import test from 'node:test';
import { fetchOrbit, fetchShelf, orbitEndpoint, orbitLink, parseShelf, shelfOrigin } from './public/shelf.mjs';

const origin = 'https://reader-1.example.ts.net';
const MiB = 1024 * 1024;
const first = { title: 'The Tide Clock', path: '/books/0001.epub', bytes: 4 };
const catalog = (books = [first]) => Buffer.from(JSON.stringify({ version: 1, books }));

test('shared shelf only uses the enrolled HTTPS site or the IPv4 loopback test server', () => {
  assert.equal(shelfOrigin(origin + ':443/?sample=epub#fragment'), origin);
  assert.equal(shelfOrigin('http://127.0.0.1:8045/'), 'http://127.0.0.1:8045');
  for (const href of [
    '', '/relative', 'https://',
    'https://ts.net', 'https://example.ts.net', 'http://reader.example.ts.net',
    'https://a.b.example.ts.net', 'https://reader.example.ts.net.invalid',
    'https://bad_.example.ts.net', 'https://-bad.example.ts.net', 'https://a.b-.ts.net',
    origin + ':8443', origin + '.', 'https://user@reader.example.ts.net',
    'http://localhost:8045', 'http://127.0.0.1.example.org', 'https://100.64.1.1', 'file:///tmp/index.html',
  ]) assert.equal(shelfOrigin(href), undefined, href);
});

test('catalog checks UTF-8, schema, numbered paths and per-book and shelf limits', () => {
  const many = Array.from({ length: 64 }, (_, i) => ({
    title: 'é'.repeat(100), path: '/books/' + String(i + 1).padStart(4, '0') + '.epub', bytes: 8 * MiB,
  }));
  assert.deepEqual(parseShelf(catalog(many)).at(-1), { index: 63, title: many[0].title, bytes: 8 * MiB });
  assert.equal(parseShelf(catalog([{ ...first, bytes: 64 * MiB }]))[0].bytes, 64 * MiB);
  const invalid = [
    Buffer.from([255]), Buffer.alloc(65537, 32), Buffer.from('null'), Buffer.from('{}'),
    Buffer.from(JSON.stringify({ version: 2, books: [first] })),
    Buffer.from(JSON.stringify({ version: 1, books: [first], other: true })),
    catalog([]), catalog([null]), catalog([first, first]),
    catalog([...many, { ...first, path: '/books/0065.epub' }]),
    catalog([{ ...many[0], bytes: many[0].bytes + 1 }, ...many.slice(1)]),
  ];
  const badFields = [
    { extra: 'ignored?' },
    ...['', ' ', null, 12, 'é'.repeat(101), '\u0000', '\ud800'].map(title => ({ title })),
    ...[0, -1, 64 * MiB + 1, 0.2, null, '4'].map(bytes => ({ bytes })),
    ...['/books/0002.epub', '/books/1.epub', '/books/0001.epub?x', '/books/0001.epub#x',
      'https://elsewhere.invalid/a', '//elsewhere.invalid/a', '/books/%2e%2e/0001.epub',
      '/books/../books/0001.epub', '/books/%30%30%30%31.epub'].map(path => ({ path })),
  ];
  for (const fields of badFields) invalid.push(catalog([{ ...first, ...fields }]));
  for (const bytes of invalid) assert.throws(() => parseShelf(bytes));
});

function mockSite(t, respond) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'location');
  const site = { href: origin + '/?private-placeholder#fragment' };
  Object.defineProperty(globalThis, 'location', { value: site, configurable: true });
  t.after(() => previous ? Object.defineProperty(globalThis, 'location', previous) : delete globalThis.location);
  return t.mock.method(globalThis, 'fetch', async (url, options) => {
    const { chunks, headers, status, redirected = false, final = url, cancel } = respond(url, options);
    const body = new ReadableStream({
      start(controller) {
        for (const chunk of chunks) controller.enqueue(chunk);
        if (!cancel) controller.close();
      },
      cancel,
    });
    const response = new Response(body, { status, headers });
    Object.defineProperties(response, { url: { value: final }, redirected: { value: redirected } });
    return response;
  });
}

test('requests omit credentials and referrer and reconstruct only exact paths', async t => {
  const calls = mockSite(t, url => ({ chunks: url.endsWith('json')
    ? [catalog().subarray(0, 8), catalog().subarray(8)]
    : [Buffer.from('ab'), Buffer.from('cd')] }));
  const { signal } = new AbortController();
  const [book] = await fetchShelf(signal);
  assert.deepEqual(Buffer.from(await fetchShelf(signal, book)), Buffer.from('abcd'));
  assert.deepEqual(calls.mock.calls.map(c => c.arguments[0]), [origin + '/shelf.json', origin + first.path]);
  for (const { arguments: [, options] } of calls.mock.calls) {
    assert.deepEqual(options, {
      mode: 'same-origin', credentials: 'omit', redirect: 'error', cache: 'no-store',
      referrerPolicy: 'no-referrer', signal,
    });
  }
  await assert.rejects(fetchShelf(signal, { ...book, index: '../' }));
  location.href = 'https://somewhere.invalid/';
  await assert.rejects(fetchShelf(signal));
  assert.equal(calls.mock.callCount(), 2);
});

test('stream checks reject redirects, errors, truncated, excessive and misleading responses', async t => {
  const book = parseShelf(catalog())[0];
  const { signal } = new AbortController();
  let next;
  mockSite(t, () => next);
  for (const fields of [
    { redirected: true }, { final: 'https://other.example.ts.net' + first.path },
    { status: 206 }, { status: 404 }, { headers: { 'Content-Length': '99' } },
    { headers: { 'Content-Length': '2' } }, { chunks: [Buffer.from('abc')] },
  ]) {
    next = { chunks: [Buffer.from('abcd')], ...fields };
    await assert.rejects(fetchShelf(signal, book));
  }
  for (const target of [book, undefined]) {
    const cancel = t.mock.fn();
    const limit = target ? book.bytes : 65536;
    next = { chunks: [Buffer.alloc(limit), Buffer.alloc(1)], cancel };
    await assert.rejects(fetchShelf(signal, target));
    assert.equal(cancel.mock.callCount(), 1);
  }
  // An aborted response arriving after the panel closed must be discarded
  // without waiting for its body, even if the transport resolves late.
  const aborted = new AbortController();
  aborted.abort();
  const cancel = t.mock.fn();
  next = { chunks: [], cancel };
  await assert.rejects(fetchShelf(aborted.signal, book), { name: 'AbortError' });
  assert.equal(cancel.mock.callCount(), 1);
});

test('BookOrbit endpoints and link roles stay within the explicitly selected origin and routes', () => {
  const root = 'https://books.invalid:8443/api/v1/opds';
  const page = root + '/catalog?page=1&size=1';
  assert.equal(orbitEndpoint('https://books.invalid:8443/read?private#fragment'), root);
  assert.equal(orbitEndpoint('http://127.0.0.1:8045'), 'http://127.0.0.1:8045/api/v1/opds');
  for (const site of ['file:///reader', 'http://books.invalid/', 'https://user@books.invalid/', 'data:,']) {
    assert.equal(orbitEndpoint(site), undefined);
  }
  assert.equal(orbitLink(root, page, '?page=2&size=1'), root + '/catalog?page=2&size=1');
  assert.equal(orbitLink(root, page, root), root);
  assert.equal(orbitLink(root, page, '8/download?fileId=3&variant=original', true),
    root + '/8/download?fileId=3&variant=original');
  for (const unsafe of [
    'https://books.invalid/api/v1/opds', 'https://other.invalid/api/v1/opds', '//books.invalid:8443/api/v1/opds',
    'https://user@books.invalid:8443/api/v1/opds', '/shelf.json', '/api/v1/opds-evil',
    '../opds/catalog', '%2e%2e/opds/catalog', '\\catalog', 'catalog#abc', 'catalog?token=private',
    'catalog?page=2&page=3', 'catalog?size=1+2', 'catalog?fileId=3', 'catalog?%70age=1',
    '8/download?fileId=3&token=private', '8/download?variant=private', '8/download?page=2',
  ]) {
    for (const downloading of [true, false]) assert.equal(orbitLink(root, page, unsafe, downloading), undefined, unsafe);
  }
  assert.equal(orbitLink(root, page, '8/download'), undefined);
  assert.equal(orbitLink(root, page, 'catalog', true), undefined);
});

test('BookOrbit checks download targets again and bounds decoded streams even with compression', async t => {
  const { signal } = new AbortController();
  const item = { acquisition: true, url: origin + '/api/v1/opds/8/download' };
  let next;
  const calls = mockSite(t, () => next);
  await assert.rejects(fetchOrbit(signal, { ...item, url: origin + '/shelf.json' }));
  location.href = 'http://127.0.0.1:8045/';
  await assert.rejects(fetchOrbit(signal, undefined, 'Basic fixture'));
  assert.equal(calls.mock.callCount(), 0);
  location.href = origin;
  const headers = { 'Content-Type': 'application/epub+zip' };
  next = { headers, chunks: [Buffer.from('ab'), Buffer.from('cd')] };
  assert.deepEqual(Buffer.from(await fetchOrbit(signal, item)), Buffer.from('abcd'));
  for (const fields of [
    { headers: { ...headers, 'Content-Length': String(64 * MiB + 1) } },
    { headers: { 'Content-Type': 'text/html' } },
    { final: origin + '/other' }, { redirected: true }, { status: 401 },
  ]) {
    const cancel = t.mock.fn();
    next = { headers, chunks: [], cancel, ...fields };
    await assert.rejects(fetchOrbit(signal, item));
    assert.equal(cancel.mock.callCount(), 1);
  }
  const cancel = t.mock.fn();
  next = { headers: { 'Content-Type': 'application/atom+xml', 'Content-Encoding': 'gzip', 'Content-Length': '9' },
    chunks: [Buffer.alloc(512 * 1024), Buffer.alloc(1)], cancel };
  await assert.rejects(fetchOrbit(signal));
  assert.equal(cancel.mock.callCount(), 1);
});
