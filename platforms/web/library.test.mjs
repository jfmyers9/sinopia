import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { createLibrary } from './public/library.mjs';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const { initSync, library_matches, library_route } = await import(pathToFileURL(resolve(out, 'sinopia_web.js')));
initSync({ module: readFileSync(resolve(out, 'sinopia_web_bg.wasm')) });

// Exercise the injected view without loading the reader, IndexedDB or a DOM package.
class Node {
  disabled = false;
  value = '';
  children = [];
  attributes = new Map();
  classList = { add: value => this.className = value };
  constructor(tag, doc) { this.tag = tag; this.ownerDocument = doc; }
  setAttribute(name, value) { this.attributes.set(name, value); }
  getAttribute(name) { return this.attributes.get(name); }
  append(...nodes) {
    if (this.tag === 'select' && !this.children.length) this.value = nodes[0].value;
    this.children.push(...nodes);
  }
  prepend(...nodes) { this.children.unshift(...nodes); }
  replaceChildren(...nodes) {
    const doc = this.ownerDocument;
    if (this.contains(doc.activeElement)) doc.activeElement = doc.body;
    this.children = nodes;
  }
  contains(node) { return node === this || this.children.some(child => child.contains(node)); }
  querySelectorAll(selector) {
    const matches = selector === '.' + this.className || selector === this.tag;
    return [...(matches ? [this] : []), ...this.children.flatMap(c => c.querySelectorAll(selector))];
  }
  focus() { if (!this.disabled) this.ownerDocument.activeElement = this; }
  click() { if (!this.disabled && !this.hidden) return this.onclick(); }
}

function book(n, title) {
  const name = `book-${n}.epub`;
  return { id: n.toString(16).padStart(16, '0'), name, title, file: new File(['sample'], name) };
}
const a = book(1, 'First');
const b = book(2, 'Second');
const c = book(3, '<img src=x onerror=alert(1)>');

function setup(...initial) {
  const doc = { createElement: tag => new Node(tag, doc), body: {} };
  doc.activeElement = doc.body;
  const dialog = { open: false, close() { this.open = false; } };
  const root = doc.createElement('div');
  root.closest = selector => selector === 'dialog' && dialog;
  const rows = [...initial];
  const calls = [];
  const errors = [];
  const store = {
    async list() {
      return rows.map(({ file, ...entry }) => ({ ...entry, size: file.size }));
    },
    async save(entry) {
      calls.push(['save', entry]);
      rows.unshift(entry);
    },
    async touch(id) {
      const index = rows.findIndex(row => row.id === id);
      if (index < 0) return;
      calls.push(['touch', id]);
      rows.unshift(...rows.splice(index, 1));
    },
    async setMark(id, field, enabled) {
      calls.push([field, id, enabled]);
      rows.find(row => row.id === id)[field] = enabled;
    },
    async file(id) {
      calls.push(['file', id]);
      return rows.find(row => row.id === id)?.file;
    },
    async remove(id) {
      calls.push(['remove', id]);
      rows.splice(rows.findIndex(row => row.id === id), 1);
    },
  };
  const host = {
    async openFile(file) {
      calls.push(['open', file]);
      await library.current(rows.find(row => row.file === file));
      return true;
    },
  };
  const library = createLibrary({
    root, store, openFile: (...args) => host.openFile(...args), notify: message => errors.push(message),
    matches: library_matches, navigate: library_route,
  });
  const all = name => root.querySelectorAll('.library-' + name);
  const get = (name, index = 0) => all(name)[index];
  const show = () => { dialog.open = true; return library.show(); };
  return { ...library, show, doc, dialog, root, calls, rows, errors, store, host, all, get };
}

test('WASM routes native library actions only on the presented surface', () => {
  const actions = ['library', 'back', 'book', 'retained', 'unavailable'];
  const routes = (shelf, book) => actions.map(action => library_route(shelf, book, action));
  assert.deepEqual(routes(false, true), ['library', 'library', 'stay', 'stay', 'stay']);
  assert.deepEqual(routes(true, true), ['stay', 'resume', 'open', 'resume', 'stay']);
  assert.deepEqual(routes(true, false), ['stay', 'exit', 'open', 'stay', 'stay']);
});

test('stale rows are inert and selecting the live book resumes without file I/O', async () => {
  const ui = setup(a, b);
  await ui.current(a);
  await ui.show();
  const stale = ui.get('open', 1);
  choose(ui, 'search', 'first');
  await stale.click();
  assert.ok(ui.dialog.open);
  await ui.get('open').click();
  assert.equal(ui.dialog.open, false);
  assert.deepEqual(ui.calls, [['touch', a.id]]);
  await ui.current({ ...a, sample: true });
  await ui.show();
  await ui.get('open').click();
  assert.deepEqual(ui.calls.slice(-3), [['file', a.id], ['open', a.file], ['touch', a.id]]);
});

test('saving is explicit, disabled without a file and deduplicated by identity', async () => {
  const ui = setup();
  await ui.show();
  assert.match(ui.get('status').textContent, /No saved books/);
  assert.ok(ui.get('add').disabled);
  assert.ok(ui.get('now').hidden);
  await ui.current({ ...a, file: null });
  assert.ok(ui.get('add').disabled);
  assert.match(ui.get('hint').textContent, /Close Library.*Open file.*Add current book/);
  await ui.current(a);
  assert.deepEqual(ui.calls, []);
  const pending = ui.get('add').click();
  assert.ok(ui.get('add').disabled);
  await ui.get('add').click();
  await pending;
  assert.deepEqual(ui.calls, [['save', a]]);
  assert.ok(ui.get('add').disabled);
  assert.equal(ui.get('open').getAttribute('aria-current'), 'true');
  assert.equal(ui.doc.activeElement, ui.get('open'));
  await ui.current({ ...a, name: 'renamed.epub' });
  assert.ok(ui.get('add').disabled);
  assert.deepEqual(ui.calls.slice(1), [['touch', a.id]]);
  await ui.get('remove').click();
  assert.deepEqual(ui.calls.at(-1), ['remove', a.id]);
  assert.equal(ui.rows.length, 0);
  assert.equal(ui.doc.activeElement, ui.get('add'));
  assert.ok(ui.dialog.open);
});

test('Continue reading uses recent order on startup and retains the live book without I/O', async () => {
  const ui = setup(b, a);
  await ui.current({ ...c, sample: true, file: null });
  await ui.show();
  choose(ui, 'sort', 'title');
  choose(ui, 'search', 'First');
  const resume = ui.get('continue');
  assert.match(resume.getAttribute('aria-label'), /Continue reading Second.*book-2.epub/);
  assert.ok(ui.get('add').hidden);
  assert.deepEqual(ui.calls, []);
  const pending = resume.click();
  await resume.click();
  await pending;
  assert.deepEqual(ui.calls, [['file', b.id], ['open', b.file], ['touch', b.id]]);
  await ui.current(c);
  const loading = ui.show();
  assert.equal(ui.get('title').textContent, c.title);
  await resume.click();
  assert.equal(ui.dialog.open, false);
  ui.root.onkeydown({ key: 'ArrowRight', target: resume, stopPropagation: () => assert.fail('stale shelf') });
  await loading;
  assert.equal(ui.calls.length, 3);
});

test('safe titles and named native buttons support keyboard navigation and removal', async () => {
  const ui = setup(a, b, c);
  await ui.show();
  assert.equal(ui.get('open', 2).children[0].textContent, c.title);
  assert.equal(ui.root.querySelectorAll('img').length, 0);
  assert.match(ui.get('open').getAttribute('aria-label'), /Open First.*book-1.epub/);
  assert.match(ui.get('remove', 1).getAttribute('aria-label'), /Remove Second/);
  assert.ok(ui.root.querySelectorAll('button').every(button => button.type === 'button'));
  ui.get('open').focus();
  function key(key) {
    let handled = false;
    let stopped = false;
    ui.root.onkeydown({
      key, target: ui.doc.activeElement,
      preventDefault() { handled = true; },
      stopPropagation() { stopped = true; },
    });
    assert.equal(stopped, !['Tab', 'Enter'].includes(key));
    return handled;
  }
  assert.equal(key('Tab'), false);
  assert.equal(key('Enter'), false);
  assert.equal(key('PageDown'), false);
  assert.ok(key('ArrowDown'));
  assert.equal(ui.doc.activeElement, ui.get('open', 1));
  key('ArrowRight');
  assert.equal(ui.doc.activeElement, ui.get('favourite', 1));
  key('ArrowRight');
  assert.equal(ui.doc.activeElement, ui.get('finished', 1));
  key('ArrowRight');
  key('End');
  assert.equal(ui.doc.activeElement, ui.get('remove', 2));
  key('Home');
  assert.equal(ui.doc.activeElement, ui.get('remove'));
  await ui.doc.activeElement.click();
  assert.equal(ui.doc.activeElement, ui.get('open'));
  assert.match(ui.get('open').getAttribute('aria-label'), /Second/);
  assert.deepEqual(ui.calls, [['remove', a.id]]);
});

test('reopens only the chosen file, touches once and shows most recent first on return', async () => {
  const ui = setup(a, b);
  await ui.show();
  assert.deepEqual(ui.calls, []);
  await ui.get('open', 1).click();
  assert.deepEqual(ui.calls, [['file', b.id], ['open', b.file], ['touch', b.id]]);
  assert.equal(ui.dialog.open, false);
  await ui.show();
  assert.match(ui.get('open').getAttribute('aria-label'), /Second/);
  assert.ok(ui.get('add').disabled);
});

test('failed storage and host operations leave a usable dialog with a visible explanation', async () => {
  const ui = setup(a);
  const reject = async () => { throw Error('denied'); };
  const list = ui.store.list;
  await ui.current(b);
  ui.store.list = reject;
  await ui.show();
  assert.equal(ui.get('retry').hidden, false);
  assert.ok(ui.get('add').disabled);
  ui.store.list = list;
  await ui.get('retry').click();
  assert.ok(ui.get('retry').hidden);
  ui.store.save = ui.store.remove = reject;
  await ui.get('add').click();
  assert.equal(ui.get('add').disabled, false);
  await ui.get('remove').click();
  const open = ui.get('open');
  ui.host.openFile = async () => false;
  await open.click();
  ui.host.openFile = reject;
  await open.click();
  ui.store.file = reject;
  await open.click();
  assert.equal(ui.errors.length, 6);
  assert.equal(ui.get('status').textContent, ui.errors.at(-1));
  assert.equal(open.disabled, false);
  assert.deepEqual(ui.rows, [a]);
  ui.rows.length = 0;
  ui.store.file = async () => undefined;
  await open.click();
  assert.match(ui.get('status').textContent, /no longer available/);
  assert.equal(ui.all('open').length, 0);
  assert.ok(ui.dialog.open);
});

test('old list and file reads cannot replace a newer view or open a stale file', async () => {
  const ui = setup(a, b);
  const first = Promise.withResolvers();
  const list = ui.store.list;
  ui.store.list = () => first.promise;
  const stale = ui.show();
  await Promise.resolve();
  ui.store.list = list;
  await ui.show();
  first.resolve([]);
  await stale;
  assert.equal(ui.all('open').length, 2);

  const file = Promise.withResolvers();
  ui.store.file = () => file.promise;
  const opening = ui.get('open').click();
  assert.ok(ui.get('remove').disabled);
  await ui.current(c);
  file.resolve(a.file);
  await opening;
  assert.deepEqual(ui.calls, []);
  assert.ok(ui.dialog.open);
  assert.equal(ui.get('title').textContent, c.title);

  const host = Promise.withResolvers();
  let selection;
  ui.host.openFile = (_, request) => { selection = request; return host.promise; };
  const late = ui.get('open').click();
  await Promise.resolve();
  assert.equal(selection.active(), true);
  ui.dialog.close();
  ui.dismiss();
  await ui.show();
  assert.equal(selection.active(), false);
  host.resolve(true);
  await late;
  assert.ok(ui.dialog.open);
  assert.equal(ui.get('open').disabled, false);
});

test('a pending explicit save keeps its original file and a new view waits for the write', async () => {
  const ui = setup();
  await ui.current(a);
  await ui.show();
  const gate = Promise.withResolvers();
  const save = ui.store.save;
  ui.store.save = async entry => {
    await gate.promise;
    await save(entry);
  };
  const adding = ui.get('add').click();
  ui.dialog.close();
  const changed = ui.current(b);
  const shown = ui.show();
  assert.equal(ui.root.getAttribute('aria-busy'), 'true');
  gate.resolve();
  await Promise.all([adding, changed, shown]);
  assert.deepEqual(ui.calls, [['save', a]]);
  assert.equal(ui.get('title').textContent, b.title);
  assert.equal(ui.get('add').disabled, false);
  assert.equal(ui.all('open').length, 1);
  assert.match(ui.get('open').getAttribute('aria-label'), /First/);
});

test('failure to update recency cannot undo a successful host open', async () => {
  const ui = setup(a, b);
  ui.store.touch = async () => { throw Error('quota'); };
  await ui.show();
  await ui.get('open', 1).click();
  assert.equal(ui.dialog.open, false);
  assert.match(ui.errors[0], /recently opened/);
  await ui.show();
  assert.equal(ui.get('title').textContent, b.title);
  assert.equal(ui.get('add').disabled, true);
});

function choose(ui, name, value) {
  const control = ui.get(name);
  control.value = value;
  if (name === 'search') control.oninput();
  else control.onchange();
}

test('shared WASM search matches across fields, combines with filters and preserves recent order', async () => {
  const one = { ...a, title: 'Été', author: 'José', favourite: true };
  const two = { ...b, title: 'Almanac', finished: true };
  const ui = setup(one, two);
  await ui.show();
  choose(ui, 'search', '  BOOK-1  ÉTÉ  josé ');
  assert.equal(ui.all('open').length, 1);
  assert.match(ui.get('open').getAttribute('aria-label'), /Été.*José/);
  choose(ui, 'filter', 'finished');
  assert.match(ui.get('status').textContent, /No matching/);
  choose(ui, 'search', '');
  assert.match(ui.get('open').getAttribute('aria-label'), /Almanac/);
  choose(ui, 'filter', 'unfinished');
  assert.equal(ui.all('open').length, 1);
  assert.match(ui.get('open').getAttribute('aria-label'), /Été/);
  choose(ui, 'filter', 'all');
  choose(ui, 'sort', 'title');
  assert.match(ui.get('open').getAttribute('aria-label'), /Almanac/);
  choose(ui, 'sort', 'name');
  assert.match(ui.get('open').getAttribute('aria-label'), /Été/);
  choose(ui, 'sort', 'recent');
  assert.match(ui.get('open').getAttribute('aria-label'), /Été/);
  assert.deepEqual(ui.calls, []);
});

test('mark actions target filtered IDs, keep keyboard focus and show only committed state', async () => {
  const ui = setup({ ...b }, { ...a });
  await ui.show();
  choose(ui, 'sort', 'title');
  await ui.get('favourite').click();
  assert.equal(ui.doc.activeElement, ui.get('favourite'));
  assert.equal(ui.get('favourite').getAttribute('aria-pressed'), 'true');
  choose(ui, 'filter', 'favourite');
  assert.equal(ui.all('open').length, 1);
  await ui.get('finished').click();
  assert.equal(ui.get('finished').getAttribute('aria-pressed'), 'true');
  assert.equal(ui.get('favourite').getAttribute('aria-pressed'), 'true');
  await ui.get('favourite').click();
  assert.equal(ui.all('open').length, 0);
  assert.equal(ui.doc.activeElement, ui.get('search'));
  assert.deepEqual(ui.calls, [['favourite', a.id, true], ['finished', a.id, true], ['favourite', a.id, false]]);
  choose(ui, 'filter', 'finished');
  ui.store.setMark = async () => { throw Error('quota'); };
  await ui.get('finished').click();
  assert.equal(ui.doc.activeElement, ui.get('finished'));
  assert.equal(ui.get('finished').getAttribute('aria-pressed'), 'true');
  assert.equal(ui.get('finished').disabled, false);
  assert.match(ui.get('status').textContent, /Could not update/);
  assert.ok(ui.dialog.open);
});

test('a full library cancels superseded searches without file reads', async t => {
  const timers = [];
  t.mock.method(globalThis, 'setTimeout', fn => timers.push(fn));
  t.mock.method(globalThis, 'clearTimeout', () => {});
  const ui = setup(...Array.from({ length: 64 }, (_, i) => book(i, 'Volume ' + i)));
  await ui.show();
  choose(ui, 'search', 'volume');
  const stale = timers.shift();
  choose(ui, 'search', 'volume 63');
  stale();
  assert.equal(timers.length, 1);
  for (let i = 0; i < 12; i++) timers.shift()();
  assert.equal(timers.length, 0);
  assert.equal(ui.all('open').length, 1);
  assert.match(ui.get('open').getAttribute('aria-label'), /Volume 63/);
  choose(ui, 'search', 'volume');
  ui.dialog.close();
  timers.shift()();
  assert.equal(timers.length, 0);
  assert.deepEqual(ui.calls, []);
});
