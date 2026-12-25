// From the repo root after building target/web and installing the existing
// platforms/web/e2e dependencies and Chromium. No sockets for either peer.
// node --test tests/conformance/x4_sync.test.mjs
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { createInterface } from 'node:readline';
import test from 'node:test';
import { serveReader } from '../../platforms/web/e2e/reader-fixture.mjs';

const { chromium, expect } = createRequire(new URL('../../platforms/web/e2e/package.json', import.meta.url))('@playwright/test');
const origin = 'https://books.invalid';
const digest = 'cb7cb42d05988b4a87504f2163a6af36';
const key = 'sinopia:progress:9ad7e5a436520384';
const json = 'application/json';

// Compile against the exact artifacts Cargo selected for the standalone client.
// Use Cargo's artifact paths for both hashed libraries and proc macros.
function buildNative(t) {
  const dir = mkdtempSync(join(tmpdir(), 'sinopia-sync-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const binary = join(dir, 'x4_sync');
  const build = execFileSync('cargo', ['build', '--locked', '--offline', '--manifest-path',
    'tools/koreader/kosync/Cargo.toml', '--message-format=json'], { encoding: 'utf8' });
  const args = ['--edition=2024', 'tests/conformance/x4_sync.rs', '-o', binary];
  for (const { filenames, target } of build.trim().split('\n').map(JSON.parse)) {
    if (!filenames?.length) continue;
    args.push('-L', 'dependency=' + dirname(filenames[0]));
    if (['sinopia_core', 'sinopia_kosync', 'serde_json'].includes(target.name)) {
      const lib = filenames.find(path => path.endsWith('.rlib'));
      args.push('--extern', target.name + '=' + lib);
    }
  }
  execFileSync('rustc', args);
  return binary;
}

test('Repeated X4 and Web handoffs reject stale confirmations and never replay a write', async t => {
  const binary = buildNative(t);
  const calls = [];
  let remote = {};
  const compare = ['GET', 'GET'];
  const publish = [...compare, 'PUT', 'GET'];
  let offset;
  let timestamp = 1700000000;
  let override;
  // Inject one competing response. The next review always sees current state.
  function changeGet(index, record) {
    override = { index, record };
  }
  function respond(host, method, url, accept, type, body) {
    const standard = host === 'kosync';
    const base = (host === 'web' ? origin : 'http://127.0.0.1:1') +
      (standard ? '' : '/api/v1/koreader') + '/syncs/progress';
    assert.equal(accept, standard ? 'application/vnd.koreader.v1+json' : json);
    assert.ok(calls.length < publish.length, 'unexpected retry');
    calls.push(method);
    if (method === 'GET') {
      assert.equal(url, base + '/' + digest);
      assert.equal(body, '');
      if (calls.length === override?.index) {
        const { record } = override;
        override = undefined;
        return record;
      }
      return remote;
    }
    assert.equal(method, 'PUT');
    assert.deepEqual(calls, ['GET', 'GET', 'PUT']);
    assert.equal(url, base);
    assert.equal(type, json);
    remote = JSON.parse(body);
    assert.equal(remote.document, digest);
    assert.ok(remote.device && remote.device_id);
    assert.equal(remote.device, host === 'web' ? 'Sinopia Web' : 'X4 Pro');
    // Hand-checked XHTML inline word and chapter-two text node, in the same EPUB.
    const web = host === 'web';
    const delta = offset - 439; // ASCII bytes since “need” within the same text node.
    assert.equal(remote.progress, web ? '/body[1]/DocFragment[2]/body[1]/p[1]/em[1]/text()[1].0'
      : '/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].' + (25 + delta));
    assert.equal(remote.percentage, (web ? 54 : 642 + 413 + delta) / (642 + 777 + 461));
    if (standard) {
      assert.equal(remote.timestamp, undefined);
      remote.timestamp = timestamp; // The standard provider dates the record.
    } else assert.equal(remote.timestamp, web ? timestamp + 5 : timestamp);
    return { document: digest, timestamp: remote.timestamp };
  }

  function native(service) {
    const child = spawn(binary, [service], { stdio: ['pipe', 'pipe', 'inherit'], timeout: 30000 });
    const done = once(child, 'close');
    const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
    t.after(async () => {
      child.stdin.end();
      assert.deepEqual(await done, [0, null]);
    });
    return async action => {
      if (action.startsWith('stale-')) changeGet(2, { ...remote, timestamp: remote.timestamp + 1 });
      // The write arrived, but verification returns the previous record.
      if (action === 'uncertain') changeGet(4, remote);
      child.stdin.write(JSON.stringify([action, offset, timestamp]) + '\n');
      for (;;) {
        const line = await lines.next();
        assert.ok(!line.done, service + ' exited during ' + action);
        if (line.value === 'done') break;
        child.stdin.write(JSON.stringify(respond(service, ...JSON.parse(line.value))) + '\n');
      }
      const writes = ['first-send', 'send', 'uncertain'].includes(action);
      assert.deepEqual(calls.splice(0), writes ? publish : compare);
    };
  }

  const browser = await chromium.launch();
  t.after(() => browser.close());
  const page = await browser.newPage({ serviceWorkers: 'block' });
  await serveReader(page, origin, async (route, url, req) => {
    const h = await req.allHeaders();
    assert.ok(h['x-auth-user'] === 'progress-only' && h['x-auth-key'] === 'd513c70327c5e88a445a05cae1aed964');
    const record = respond('web', req.method(), url.href, h.accept, h['content-type'], req.postData() ?? '');
    await route.fulfill({ json: record });
  });
  await page.addInitScript(key => localStorage.setItem(key, '2:0:54'), key);
  await page.goto(origin + '/?sample=epub');
  const button = name => page.getByRole('button', { name, exact: true });
  const saved = () => page.evaluate(key => localStorage.getItem(key), key);
  const status = page.locator('#sync-status');
  await expect(page.locator('#content')).not.toBeEmpty();
  await button('Reading settings').click();
  await button('KOReader Sync').click();
  await page.getByLabel('Sync username').fill('progress-only');
  await page.getByLabel('Sync password').fill('sync-password');
  const bookorbit = native('bookorbit');
  const standard = native('kosync');
  // Three word starts in the same ASCII run of chapter two. Vary both the
  // position and the event time without resetting the peer, login or clients.
  let previous;
  for (const [action, byte, text] of [
    ['first-send', 439, 'need the other key'],
    ['uncertain', 444, 'the other key'],
    ['send', 448, 'other key'],
  ]) {
    offset = byte;
    timestamp += 10;
    await page.clock.setFixedTime((timestamp + 5) * 1000);
    await bookorbit(action);

    // The first restore sees a revision-only race. Later pushes compare a
    // previous X4 passage, then see the new one on the confirmation GET.
    if (previous) changeGet(1, previous);
    else changeGet(2, { ...remote, timestamp: timestamp + 1 });
    await button(previous ? 'Compare again' : 'Sign in and compare').click();
    await button(previous ? 'Push local' : 'Use remote').click();
    assert.deepEqual(calls, ['GET']);
    await button(previous ? 'Confirm push' : 'Confirm local restore').click();
    await expect(status).toContainText('changed');
    assert.equal(await saved(), '2:0:54');
    assert.deepEqual(calls.splice(0), compare);
    previous = remote;

    await button('Compare again').click();
    await expect(page.locator('#sync-remote')).toContainText('Chapter 2 · Byte ' + byte);
    await expect(page.locator('#sync-passage')).toHaveText(new RegExp('^' + text));
    await button('Use remote').click();
    await button('Confirm local restore').click();
    await expect(status).toContainText('saved locally');
    assert.equal(await saved(), '2:1:' + byte);
    assert.deepEqual(calls.splice(0), compare);
    await button('Undo local restore').click();
    await expect(status).toContainText('Restored');
    await button('Compare again').click();
    await button('Push local').click();
    assert.deepEqual(calls, ['GET']);
    await button('Confirm push').click();
    await expect(status).toContainText('Push verified');
    assert.deepEqual(calls.splice(0), publish);
    assert.equal(await saved(), '2:0:54');

    // Replay the Web PUT unchanged to both native profiles.
    for (const client of [bookorbit, standard]) {
      await client('stale-send');
      await client('stale-restore');
      await client('restore');
    }
  }
  remote = {};
  await standard('first-send');
});
