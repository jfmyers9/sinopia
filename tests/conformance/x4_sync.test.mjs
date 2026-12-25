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

test('X4 manual client and Web exchange exact passages and reject stale confirmations', async t => {
  const binary = buildNative(t);
  const calls = [];
  let remote = {};
  let compete = false;
  function respond(host, method, url, accept, type, body) {
    const standard = host === 'kosync';
    const base = (host === 'web' ? origin : 'http://127.0.0.1:1') +
      (standard ? '' : '/api/v1/koreader') + '/syncs/progress';
    assert.equal(accept, standard ? 'application/vnd.koreader.v1+json' : json);
    calls.push(method);
    if (method === 'GET') {
      assert.equal(url, base + '/' + digest);
      assert.equal(body, '');
      // Change only the revision on the confirmation GET. Keep the original
      // PUT intact for the subsequent independent successful handoff.
      if (compete && calls.length === 2) return { ...remote, timestamp: remote.timestamp + 1 };
      return remote;
    }
    assert.equal(method, 'PUT');
    assert.equal(url, base);
    assert.equal(type, json);
    remote = JSON.parse(body);
    assert.equal(remote.document, digest);
    assert.ok(remote.device && remote.device_id);
    assert.equal(remote.device, host === 'web' ? 'Sinopia Web' : 'X4 Pro');
    // Hand-checked XHTML inline word and chapter-two text node, in the same EPUB.
    const web = host === 'web';
    assert.equal(remote.progress, web ? '/body[1]/DocFragment[2]/body[1]/p[1]/em[1]/text()[1].0'
      : '/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25');
    assert.equal(remote.percentage, (web ? 54 : 642 + 413) / (642 + 777 + 461));
    if (standard) {
      assert.equal(remote.timestamp, undefined);
      remote.timestamp = 123; // The standard provider dates the record.
    } else if (web) assert.ok(Number.isSafeInteger(remote.timestamp) && remote.timestamp > 0);
    else assert.equal(remote.timestamp, 123);
    return { document: digest, timestamp: remote.timestamp };
  }

  async function native(service, action) {
    compete = action.startsWith('stale-');
    const child = spawn(binary, [service, action], { stdio: ['pipe', 'pipe', 'inherit'], timeout: 15000 });
    const done = once(child, 'close');
    try {
      for await (const line of createInterface({ input: child.stdout })) {
        child.stdin.write(JSON.stringify(respond(service, ...JSON.parse(line))) + '\n');
      }
      assert.deepEqual(await done, [0, null]);
      assert.deepEqual(calls.splice(0), action === 'send' ? ['GET', 'GET', 'PUT', 'GET'] : ['GET', 'GET']);
    } finally {
      if (child.exitCode === null) child.kill();
    }
  }

  await native('bookorbit', 'send');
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
  await button('Sign in and compare').click();
  await expect(page.locator('#sync-remote')).toContainText('Chapter 2 · Byte 439');
  await expect(page.locator('#sync-passage')).toContainText('need the other key');
  await button('Use remote').click();
  assert.deepEqual(calls, ['GET']);
  compete = true;
  await button('Confirm local restore').click();
  await expect(status).toContainText('changed');
  assert.equal(await saved(), '2:0:54');
  assert.deepEqual(calls.splice(0), ['GET', 'GET']);

  compete = false;
  await button('Compare again').click();
  await button('Use remote').click();
  await button('Confirm local restore').click();
  await expect(status).toContainText('saved locally');
  assert.equal(await saved(), '2:1:439');
  assert.deepEqual(calls.splice(0), ['GET', 'GET']);
  await button('Undo local restore').click();
  await expect(status).toContainText('Restored');
  await button('Compare again').click();
  await button('Push local').click();
  assert.deepEqual(calls, ['GET']);
  await button('Confirm push').click();
  await expect(status).toContainText('Push verified');
  assert.deepEqual(calls.splice(0), ['GET', 'GET', 'PUT', 'GET']);
  assert.equal(await saved(), '2:0:54');

  // Web is BookOrbit-only. Replay its exact published record as input for
  // both native profiles. No pointer translation or client mapping fixture.
  for (const service of ['bookorbit', 'kosync']) {
    await native(service, 'stale-send');
    await native(service, 'stale-restore');
    await native(service, 'restore');
  }
  remote = {};
  await native('kosync', 'send');
});
