import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const { initSync, DictionaryImport, Reader } = await import(pathToFileURL(resolve(out, 'sinopia_web.js')));
const { createDictionary } = await import(pathToFileURL(resolve(out, 'dictionary.mjs')));
initSync({ module: readFileSync(resolve(out, 'sinopia_web_bg.wasm')) });

function fixture(entries, name = 'Pocket') {
  const index = [];
  const data = [];
  let offset = 0;
  for (const [word, body] of entries) {
    const bytes = Buffer.from(body);
    const fields = Buffer.alloc(8);
    fields.writeUInt32BE(offset);
    fields.writeUInt32BE(bytes.length, 4);
    index.push(Buffer.from(word + '\0'), fields);
    data.push(bytes);
    offset += bytes.length;
  }
  const idx = Buffer.concat(index);
  const ifo = Buffer.from([
    "StarDict's dict ifo file", 'version=3.0.0', 'bookname=' + name,
    'wordcount=' + entries.length, 'idxfilesize=' + idx.length, 'sametypesequence=m',
  ].join('\n'));
  const dict = Buffer.concat(data);
  const files = [new File([dict], name + '.dict'), new File([ifo], name + '.ifo'),
    new File([idx], name + '.idx')];
  return { files, ifo, idx, dict };
}

test('WASM validates a bounded batch and cannot publish a damaged tail', () => {
  const entries = Array(1024).fill(['sea', 'Ocean']);
  for (const last of ['tide', 'early']) {
    const { ifo, idx, dict } = fixture([...entries, [last, 'Current']]);
    const job = new DictionaryImport(ifo, idx.length, dict.length);
    assert.throws(() => job.step(), /read dictionary/);
    assert.throws(() => job.append(Buffer.alloc(idx.length + 1)), /read dictionary/);
    job.append(idx.subarray(0, 7));
    job.append(idx.subarray(7));
    job.append(dict);
    assert.equal(job.step(), undefined);
    if (last === 'early') {
      assert.throws(() => job.step(), /index/);
      assert.throws(() => job.step(), /index/);
    } else {
      const ready = job.step();
      assert.equal(ready.lookup('Sea'), 'Ocean');
      assert.equal(ready.lookup('tide'), 'Current');
      assert.equal(ready.lookup('missing'), undefined);
      ready.free();
    }
    job.free();
  }
});

// Minimal native controls for driving the real dialog module in Node.
function dialog() {
  const warnings = [];
  const elements = [];
  const document = {
    createElement(tag) {
      const node = {
        tag, children: [], ownerDocument: document, classList: { add() {} },
        setAttribute(key, value) { this[key] = value; },
        append(...items) { this.children.push(...items); },
        replaceChildren() { this.children = []; this.value = ''; },
        get length() { return this.children.length; },
      };
      elements.push(node);
      return node;
    },
  };
  const root = document.createElement('div');
  const api = createDictionary({ root, notify: message => warnings.push(message) });
  const picker = elements.find(node => node.type === 'file');
  const words = elements.find(node => node.tag === 'select');
  const lookup = elements.find(node => node.textContent === 'Look up');
  const result = elements.find(node => node.className === 'dictionary-result');
  return {
    ...api, warnings, words, result, lookup,
    importFiles(files) {
      picker.files = files;
      return picker.onchange();
    },
    find(word) {
      assert.ok(words.children.some(option => option.value === word));
      assert.equal(lookup.disabled, false);
      words.value = word;
      words.onchange();
      assert.equal(result.textContent, '');
      lookup.onclick();
      return result.textContent;
    },
  };
}

test('visible Unicode words, safe text, misses and damaged definitions preserve a WASM passage', async () => {
  const view = dialog();
  const reader = new Reader('“Cafe\u0301,” l’île — broken missing.\n'.repeat(50), 480, 800, 24, 30, 6, 0);
  assert.ok(reader.turn(true));
  const anchor = reader.start;
  const pixels = reader.render();
  view.show(reader.content);
  assert.deepEqual(view.words.children.map(item => item.value), ['Cafe\u0301', 'l’île', 'broken', 'missing']);
  assert.equal(view.lookup.disabled, true);
  const literal = '<img src=x>\nCoffee shop';
  const { files } = fixture([['broken', [0xff]], ['cafe\u0301', literal], ['l’île', 'Island']]);
  await view.importFiles(files);
  assert.equal(view.find('Cafe\u0301'), literal);
  assert.equal(view.find('missing'), 'No definition found.');
  assert.match(view.find('broken'), /Damaged/);
  assert.equal(view.find('l’île'), 'Island');
  view.close();
  assert.equal(reader.start, anchor);
  assert.deepEqual(reader.render(), pixels);
  reader.free();

  view.show('… !!! ' + 'é'.repeat(128));
  assert.equal(view.lookup.disabled, true);
  assert.match(view.result.textContent, /No searchable words/);
  view.show('l’île');
  assert.deepEqual(view.words.children.map(item => item.value), ['l’île']);
  assert.equal(view.find('l’île'), 'Island');
});

test('checks all names and sizes before reading and retains the previous dictionary on failure', async () => {
  const view = dialog();
  view.show('Sea');
  const { files } = fixture([['sea', 'Ocean']]);
  await view.importFiles(files);
  let reads = 0;
  const fake = (name, size = 1) => ({ name, size, slice() { reads++; throw Error('unexpected read'); } });
  const parts = [fake('a.ifo'), fake('a.idx'), fake('a.dict')];
  for (const invalid of [
    parts.slice(0, 2), [...parts, parts[0]], [parts[0], parts[0], parts[2]],
    [parts[0], parts[1], fake('other.dict')], [parts[0], parts[1], fake('a.dict.dz')],
    [fake('a.ifo', 8193), parts[1], parts[2]],
    [parts[0], fake('a.idx', 8 * 1024 * 1024 + 1), parts[2]],
    [parts[0], parts[1], fake('a.dict', 32 * 1024 * 1024 + 1)],
    [parts[0], parts[1], fake('a.dict', 0)],
  ]) {
    const before = view.warnings.length;
    await view.importFiles(invalid);
    assert.equal(view.warnings.length, before + 1);
    assert.equal(reads, 0);
  }
  await view.importFiles(fixture([['tide', 'A'], ['sea', 'B']]).files);
  assert.match(view.result.textContent, /index/);
  assert.equal(view.find('Sea'), 'Ocean');
  await view.importFiles(fixture([['sea', 'Water']], 'Replacement').files);
  assert.equal(view.find('Sea'), 'Water');
});

test('bounded file slices and validation batches reach the last entry', async t => {
  const view = dialog();
  view.show('Tide');
  const { files } = fixture([...Array(22000).fill(['sea', 'Salt water.\n']), ['tide', 'Current']]);
  const reads = [];
  for (const file of files) {
    const slice = file.slice.bind(file);
    t.mock.method(file, 'slice', (start, end) => {
      reads.push([file.name, start, end]);
      return slice(start, end);
    });
  }
  const batches = t.mock.method(DictionaryImport.prototype, 'step');
  await view.importFiles(files);
  assert.deepEqual(view.warnings, []);
  assert.equal(batches.mock.callCount(), Math.ceil(22001 / 1024));
  assert.ok(reads.every(([, start, end]) => end - start <= 256 * 1024));
  for (const name of ['Pocket.idx', 'Pocket.dict']) {
    assert.ok(reads.some(([file, start]) => file === name && start === 256 * 1024));
  }
  assert.equal(view.find('Tide'), 'Current');
});

test('closing during validation drops the WASM job and suppresses stale callbacks', async t => {
  const view = dialog();
  view.show('Sea');
  await view.importFiles(fixture([['sea', 'Ocean']]).files);
  const started = Promise.withResolvers();
  const step = DictionaryImport.prototype.step;
  const batches = t.mock.method(DictionaryImport.prototype, 'step', function () {
    const result = step.call(this);
    started.resolve(result);
    return result;
  });
  const release = t.mock.method(DictionaryImport.prototype, 'free');
  const loading = view.importFiles(fixture(Array(2049).fill(['sea', 'Pending'])).files);
  assert.equal(await started.promise, undefined);
  view.close();
  assert.equal(release.mock.callCount(), 1);
  view.show('Sea');
  await loading;
  assert.equal(batches.mock.callCount(), 1);
  assert.equal(release.mock.callCount(), 1);
  assert.equal(view.find('Sea'), 'Ocean');
  assert.deepEqual(view.warnings, []);
});

test('a late file read cannot replace a newer import or report a stale failure', async () => {
  const view = dialog();
  view.show('Sea');
  const late = Promise.withResolvers();
  const { files } = fixture([['sea', 'Old']]);
  files[1].slice = () => ({ arrayBuffer: () => late.promise });
  const pending = view.importFiles(files);
  await view.importFiles(fixture([['sea', 'New']]).files);
  late.reject(Error('stale read'));
  await pending;
  assert.deepEqual(view.warnings, []);
  assert.equal(view.find('Sea'), 'New');
});
