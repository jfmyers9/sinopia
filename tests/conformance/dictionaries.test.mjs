// Run from the repository root after building the dictionary example and Web.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

const target = resolve(process.env.CARGO_TARGET_DIR || 'target');
const cli = (...args) => execFileSync(
  process.env.SINOPIA_TEST_DICTIONARY || join(target, 'debug/examples/dictionary'), args,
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
