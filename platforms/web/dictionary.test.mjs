import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { compressedDictionary } from './e2e/dictionary-fixture.mjs';

const out = resolve(process.env.CARGO_TARGET_DIR || 'target', 'web');
const { initSync, DictionaryImport, Reader, WebDictionary } = await import(pathToFileURL(resolve(out, 'sinopia_web.js')));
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
        focus() { document.activeElement = this; },
        click() { if (!this.disabled && !this.hidden) this.onclick?.(); },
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
  const [words, sources] = elements.filter(node => node.tag === 'select');
  const add = elements.find(node => node.textContent === 'Choose files');
  const replace = elements.find(node => node.textContent === 'Replace files');
  const remove = elements.find(node => node.textContent === 'Remove');
  const stop = elements.find(node => node.textContent === 'Cancel import');
  const lookup = elements.find(node => node.textContent === 'Look up');
  const result = elements.find(node => node.className === 'dictionary-result');
  return {
    ...api, warnings, words, result, lookup, sources, add, remove, replace, stop,
    select(index) {
      sources.value = String(index);
      sources.onchange();
    },
    importFiles(files, overwrite = false) {
      if (overwrite) replace.click();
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
    [parts[0], parts[1], fake('other.dict')], [parts[0], parts[1], fake('a.dz')],
    [parts[0], parts[1], fake('a.syn')], [...parts, fake('a.dict.dz')],
    [...parts, fake('other.syn')], [...parts, fake('a.syn', 8 * 1024 * 1024 + 1)],
    [parts[0], parts[1], fake('a.dict.dz', 32 * 1024 * 1024 + 1)],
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

test('DictZip and optional synonyms share the same long HTML definition', async () => {
  const view = dialog();
  view.show('Sea Ocean');
  const body = '<p><b>Sea</b> &amp; shore</p><p>' + 'Wave '.repeat(2400) + 'End.</p>';
  const files = compressedDictionary(body).map(({ name, buffer }) => new File([buffer], name));
  await view.importFiles(files);
  assert.deepEqual(view.warnings, []);
  const definition = view.find('Sea');
  assert.match(definition, /^Sea & shore/);
  assert.match(definition, /Wave End\.$/);
  assert.ok(definition.length > 8192);
  assert.equal(view.find('Ocean'), definition);
  const invalid = new File([Buffer.from('ocean\0\0\0\0\x01')], 'Coast.syn');
  await view.importFiles([invalid, ...files.slice(1)], true);
  assert.equal(view.warnings.length, 1);
  assert.equal(view.find('Ocean'), definition);
  await view.importFiles(files.slice(1), true);
  assert.equal(view.warnings.length, 1);
  assert.equal(view.find('Sea'), definition);
  assert.equal(view.find('Ocean'), 'No definition found.');
  view.dispose();
});

test('WASM limits and validates the complete synonym index before publishing', () => {
  const { ifo, idx, dict } = fixture([['sea', 'Water']]);
  const metadata = Buffer.concat([ifo, Buffer.from('\nsynwordcount=1024\n')]);
  const synonyms = Buffer.from('ocean\0\0\0\0\0'.repeat(1024));
  assert.throws(() => new DictionaryImport(metadata, idx.length, dict.length, 8 * 1024 * 1024 + 1), /limit/);
  const job = new DictionaryImport(metadata, idx.length, dict.length, synonyms.length);
  job.append(idx);
  job.append(dict);
  job.append(synonyms.subarray(0, -1));
  assert.throws(() => job.step(), /read dictionary/);
  assert.throws(() => job.append(Buffer.alloc(2)), /read dictionary/);
  job.append(synonyms.subarray(-1));
  assert.equal(job.step(), undefined);
  const ready = job.step();
  assert.equal(ready.lookup('ocean'), 'Water');
  ready.free();
  job.free();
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

test('four named sources support repeated lookup, replacement and prompt WASM release', async t => {
  const view = dialog();
  const free = t.mock.method(WebDictionary.prototype, 'free');
  const lookup = t.mock.method(WebDictionary.prototype, 'lookup');
  view.show('Sea Tide');
  for (const name of ['Pocket', 'Pocket', '<i>water</i>', 'Fourth']) {
    const n = view.sources.length;
    await view.importFiles(fixture([['sea', 'Sea ' + n], ['tide', 'Tide ' + n]], name).files);
    assert.equal(view.sources.value, String(n));
    assert.equal(view.result.textContent, '');
    assert.equal(view.find('Sea'), 'Sea ' + n);
    assert.equal(view.find('Tide'), 'Tide ' + n);
  }
  assert.equal(view.add.disabled, true);
  assert.deepEqual(view.sources.children.map(node => node.textContent),
    ['1 · Pocket', '2 · Pocket', '3 · <i>water</i>', '4 · Fourth']);
  const extra = fixture([['sea', 'Extra']]);
  const reads = t.mock.method(extra.files[1], 'slice');
  await view.importFiles(extra.files);
  assert.equal(reads.mock.callCount(), 0);
  assert.match(view.result.textContent, /Remove or replace/);
  assert.equal(view.find('Tide'), 'Tide 3');
  view.select(1);
  assert.equal(view.result.textContent, '');
  assert.equal(view.words.value, 'Tide');
  assert.equal(view.find('Tide'), 'Tide 1');
  const old = lookup.mock.calls.at(-1).this;
  await view.importFiles(fixture([['tide', 'A'], ['sea', 'B']]).files, true);
  assert.match(view.result.textContent, /index/);
  assert.equal(free.mock.callCount(), 0);
  assert.equal(view.find('Sea'), 'Sea 1');
  await view.importFiles(extra.files, true);
  assert.equal(free.mock.callCount(), 1);
  assert.equal(free.mock.calls[0].this, old);
  assert.equal(view.result.textContent, '');
  assert.equal(view.sources.length, 4);
  assert.equal(view.find('Sea'), 'Extra');
  view.close();
  view.show('Sea Tide');
  assert.equal(view.find('Sea'), 'Extra');
  view.remove.click();
  assert.equal(free.mock.callCount(), 2);
  assert.equal(view.add.disabled, false);
  assert.equal(view.result.textContent, '');
  assert.equal(view.find('Sea'), 'Sea 2');
  view.dispose();
  view.dispose();
  assert.equal(new Set(free.mock.calls.map(call => call.this)).size, 5);
  assert.equal(free.mock.callCount(), 5);
  assert.equal(view.sources.length, 0);
  assert.equal(view.lookup.disabled, true);
});

test('a replacement counts its predecessor against 64 MiB before any new read', async () => {
  const view = dialog();
  view.show('Sea');
  const { files } = fixture([['sea', 'Ocean']]);
  // A real 24 MiB WASM payload. Supply repeated local chunks without a
  // second full JS allocation. Only the first five bytes are indexed.
  const MiB = 1024 * 1024;
  const zeros = new ArrayBuffer(256 * 1024);
  const first = zeros.slice(0);
  new Uint8Array(first).set(Buffer.from('Ocean'));
  files[0] = {
    name: 'Pocket.dict', size: 24 * MiB,
    slice(start) { return { arrayBuffer: async () => start ? zeros : first }; },
  };
  await view.importFiles(files);
  assert.equal(view.find('Sea'), 'Ocean');
  let reads = 0;
  const fake = (ext, size) => ({ name: 'Large.' + ext, size, slice() { reads++; throw Error('read'); } });
  const large = [fake('ifo', 1), fake('idx', 8 * MiB), fake('dict', 32 * MiB)];
  const compressed = [fake('ifo', 1), fake('idx', 1), fake('dict.dz', 32 * MiB), fake('syn', 8 * MiB)];
  for (const replace of [false, true]) {
    for (const pending of [large, compressed]) {
      await view.importFiles(pending, replace);
      assert.match(view.result.textContent, /64 MiB/);
      assert.equal(reads, 0);
      assert.equal(view.find('Sea'), 'Ocean');
    }
  }
  view.remove.click();
  assert.equal(view.lookup.disabled, true);
  assert.equal(view.add.textContent, 'Choose files');
  await view.importFiles(large);
  assert.equal(reads, 1);
});

test('Cancel import drops a pending replacement even if a data slice resolves later', async t => {
  const view = dialog();
  view.show('Sea Tide');
  await view.importFiles(fixture([['sea', 'Ocean']]).files);
  assert.equal(view.find('Sea'), 'Ocean');
  const release = t.mock.method(DictionaryImport.prototype, 'free');
  const blocked = Promise.withResolvers();
  const data = Promise.withResolvers();
  const { files, dict } = fixture([['sea', 'Late']]);
  files[0].slice = () => ({ arrayBuffer() { blocked.resolve(); return data.promise; } });
  const loading = view.importFiles(files, true);
  await blocked.promise;
  assert.equal(view.stop.hidden, false);
  assert.equal(view.result.textContent, '');
  assert.equal(view.lookup.disabled, true);
  view.stop.click();
  assert.equal(release.mock.callCount(), 1);
  assert.equal(view.find('Sea'), 'Ocean');
  data.resolve(dict);
  await loading;
  assert.equal(release.mock.callCount(), 1);
  assert.equal(view.result.textContent, 'Ocean');
  assert.equal(view.sources.length, 1);
  assert.deepEqual(view.warnings, []);
  view.dispose();
});

test('a held word uses the active dictionary or waits for the first successful import', async () => {
  const view = dialog();
  view.show('Sea Tide', 'Tide');
  assert.equal(view.words.value, 'Tide');
  await view.importFiles([]);
  assert.equal(view.words.value, 'Tide');
  await view.importFiles(fixture([['Sea', 'Ocean'], ['Tide', 'Current']]).files);
  assert.equal(view.result.textContent, 'Current');
  view.close();
  view.show('Sea Tide', 'Sea');
  assert.equal(view.words.value, 'Sea');
  assert.equal(view.result.textContent, 'Ocean');
  view.dispose();

  view.show('Sea Tide', 'Tide');
  view.words.value = 'Sea';
  view.words.onchange();
  await view.importFiles(fixture([['Sea', 'Ocean']]).files);
  assert.equal(view.result.textContent, '');
  assert.equal(view.find('Sea'), 'Ocean');
  view.dispose();
});
