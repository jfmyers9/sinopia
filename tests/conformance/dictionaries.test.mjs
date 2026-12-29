// Run from the repository root after building the dictionary example and Web.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

const target = resolve(process.env.CARGO_TARGET_DIR || 'target');
const cli = (...args) => execFileSync(join(target, 'debug/examples/dictionary'), args,
  { encoding: 'utf8' }).trimEnd();
const { initSync, DictionaryImport } = await import(pathToFileURL(join(target, 'web/sinopia_web.js')));
initSync({ module: readFileSync(join(target, 'web/sinopia_web_bg.wasm')) });

test('desktop and Web read the same two sets installed for a device', t => {
  const root = mkdtempSync(join(tmpdir(), 'sinopia dictionaries '));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const samples = join(root, 'samples');
  const state = join(root, 'Sinopia');
  mkdirSync(state);
  execFileSync('python3', ['tools/dictionaries/sample.py', samples]);

  const meanings = [];
  for (const [stem, slot] of [['dictionary', '1'], ['dictionary2', '2']]) {
    const source = join(samples, stem + '.ifo');
    cli('check', source);
    cli('install', source, state, slot);
    const [ifo, idx, dict] = ['ifo', 'idx', 'dict'].map(ext => {
      const name = stem + '.' + ext;
      const installed = readFileSync(join(state, name));
      assert.deepEqual(installed, readFileSync(join(samples, name)));
      return installed;
    });
    const job = new DictionaryImport(ifo, idx.length, dict.length);
    t.after(() => job.free());
    job.append(idx);
    job.append(dict);
    const ready = job.step(); // Both samples fit a single validation batch.
    assert.ok(ready);
    t.after(() => ready.free());
    const probes = [['The', 'the'], ['Harbour', 'harbour']];
    if (slot === '1') probes.push(['ÉCOLE', 'école'], ['Reader’s', "reader's"]);
    for (const [query, headword] of probes) {
      const expected = cli('lookup', source, headword);
      assert.ok(expected);
      assert.equal(cli('lookup', source, query), expected);
      assert.equal(ready.lookup(query), expected);
    }
    meanings.push(ready.lookup('Harbour'));
  }
  assert.notEqual(meanings[0], meanings[1]);
});

test('original DictZip, HTML and synonym files survive device install and match Web', async t => {
  const { compressedDictionary } = await import('../../platforms/web/e2e/dictionary-fixture.mjs');
  const { writeFileSync } = await import('node:fs');
  const root = mkdtempSync(join(tmpdir(), 'sinopia-dictzip-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const state = join(root, 'Sinopia');
  mkdirSync(state);
  const example = 'Salt & fresh water. '.repeat(900).trimEnd();
  const files = compressedDictionary('<b>Sea</b><p>' + example.replaceAll('&', '&amp;') + '</p>');
  for (const {name, buffer} of files) writeFileSync(join(root, name), buffer);
  cli('install', join(root, 'Coast.ifo'), state, '3');
  const [syn, data, ifo, idx] = files.map(({name, buffer}) => {
    const installed = readFileSync(join(state, name.replace('Coast.', 'dictionary3.')));
    assert.deepEqual(installed, buffer);
    return installed;
  });
  const job = new DictionaryImport(ifo, idx.length, data.length, syn.length);
  t.after(() => job.free());
  for (const bytes of [idx, data, syn]) job.append(bytes);
  const ready = job.step();
  assert.ok(ready);
  t.after(() => ready.free());
  for (const query of ['sea', 'Ocean']) {
    const text = cli('lookup', join(state, 'dictionary3.ifo'), query);
    assert.equal(text, 'Sea\n' + example);
    assert.equal(ready.lookup(query), text);
  }
});
