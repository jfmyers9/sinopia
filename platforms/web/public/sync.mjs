// BookOrbit KOReader progress. No OPDS credentials, cookies, redirects,
// configurable URLs or background writes during browser shutdown.
import { sync_key } from './sinopia_web.js';
import { seekPassage } from './position.mjs';

const limit = 16 * 1024;
const denied = Symbol('sync credentials rejected');
const originChanged = Symbol('sync origin changed');
const stale = Symbol('review changed');
const remoteChanged = Symbol('BookOrbit record changed');
const storage = Symbol('save unavailable');

export function syncServer(href) {
  let site;
  try { site = new URL(href); } catch { return; }
  if (site.protocol === 'https:' && !site.username && !site.password) {
    return site.origin + '/api/v1/koreader';
  }
}

function valid(ok) {
  if (!ok) throw Error('Invalid sync response.');
}

function checkOrigin(server) {
  if (!server || server !== syncServer(location.href)) throw originChanged;
}

async function readRecord(response, signal) {
  const body = response.body?.getReader();
  try {
    const length = response.headers.get('Content-Length');
    valid(body && (length === null || (/^\d+$/.test(length) && Number(length) <= limit)));
    const bytes = new Uint8Array(limit);
    let offset = 0;
    for (;;) {
      const { value, done } = await body.read();
      signal.throwIfAborted();
      if (done) break;
      valid(value.byteLength <= limit - offset);
      bytes.set(value, offset);
      offset += value.byteLength;
    }
    if (length !== null && !response.headers.has('Content-Encoding')) valid(offset === Number(length));
    const wire = new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(0, offset));
    const record = JSON.parse(wire);
    valid(record && typeof record === 'object' && !Array.isArray(record));
    // The protocol uses flat objects. Keep unknown scalar revision fields,
    // reject ambiguous duplicate keys and compare independently of key order.
    valid(Object.values(record).every(value => value === null ||
      ['string', 'boolean'].includes(typeof value) || Number.isFinite(value)));
    const keys = new Set();
    for (const [, key, colon] of wire.matchAll(/("(?:[^"\\]|\\.)*")\s*(:?)/gu)) {
      if (!colon) continue;
      const name = JSON.parse(key);
      valid(!keys.has(name));
      keys.add(name);
    }
    valid(keys.size === Object.keys(record).length);
    return { record, wire: JSON.stringify(record, [...keys].sort()) };
  } finally {
    body?.releaseLock();
  }
}

export async function exchange(account, document, signal, update) {
  const { server } = account;
  checkOrigin(server);
  valid(/^[a-f0-9]{32}$/.test(document));
  const url = server + '/syncs/progress' + (update ? '' : '/' + document);
  const headers = { Accept: 'application/json', 'X-Auth-User': account.user, 'X-Auth-Key': account.key };
  let body;
  if (update) {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify({ document, device: 'Sinopia Web', device_id: account.device,
      progress: update.pointer, percentage: update.fraction, timestamp: update.timestamp });
    valid(new TextEncoder().encode(body).length <= limit);
  }
  const request = new AbortController();
  const abort = () => request.abort();
  signal.throwIfAborted();
  signal.addEventListener('abort', abort, { once: true });
  const timer = setTimeout(abort, 15000);
  try {
    const response = await fetch(url, {
      method: update ? 'PUT' : 'GET', headers, body, signal: request.signal,
      mode: 'same-origin', credentials: 'omit', redirect: 'error', referrerPolicy: 'no-referrer', cache: 'no-store',
    });
    request.signal.throwIfAborted();
    checkOrigin(server);
    valid(!response.redirected && response.url === url);
    if (response.status === 401 || response.status === 403) throw denied;
    valid(response.status === 200);
    const { record, wire } = await readRecord(response, request.signal);
    checkOrigin(server);
    if (!update && !Object.keys(record).length) return { wire };
    valid(record.document === document);
    const timestamp = record.timestamp;
    if (update || timestamp != null) valid(Number.isSafeInteger(timestamp) && timestamp >= 0);
    if (!update) {
      valid(Number.isFinite(record.percentage) && record.percentage >= 0 && record.percentage <= 1);
      for (const field of ['progress', 'device', 'device_id']) {
        valid(record[field] == null || typeof record[field] === 'string');
      }
    }
    return { wire, record };
  } finally {
    clearTimeout(timer);
    signal.removeEventListener('abort', abort);
    request.abort();
  }
}

const percent = n => Number.isFinite(n) ? (100 * n).toFixed(1) + '%' : 'Unknown percentage';
const describe = (chapter, byte) => 'Chapter ' + (chapter + 1) + ' · Byte ' + byte;

export function createSync({ get, current, layout, apply }) {
  const dialog = get('tools');
  const server = syncServer(location.href);
  const field = id => get('sync-' + id);
  const user = field('user');
  const password = field('password');
  const reveal = field('reveal');
  const auto = field('auto');
  const status = field('status');
  const compare = field('compare');
  const confirm = field('confirm');
  const cancel = field('cancel');
  const finish = field('finish');
  let account, request, review, baseline, undo, pending;
  let modified = 0, onOpen = false, uncertain = false, estimated = false;
  // Scoped to this login and both identities. Keep just the last agreed
  // anchor per book, never a full catalog of remote records.
  const agreed = new Map();

  function agree(now, wire) {
    const id = now.document + ':' + now.key;
    agreed.delete(id);
    if (agreed.size >= 64) agreed.delete(agreed.keys().next().value);
    agreed.set(id, now.local);
    baseline = { wire, local: now.local };
  }

  function clearReview() {
    review?.mapping.free();
    review = pending = undefined;
    if (compare.nextElementSibling === confirm) field('session').after(compare);
    field('review').hidden = confirm.hidden = true;
    field('use').hidden = field('push').hidden = true;
    field('remote').textContent = field('passage').textContent = '';
  }

  function showPassword(visible) {
    password.type = visible ? 'text' : 'password';
    reveal.textContent = visible ? 'Hide' : 'Show';
    reveal.setAttribute('aria-label', reveal.textContent + ' password');
  }

  function clearLogin() {
    showPassword(false);
    user.value = password.value = '';
  }

  function dismiss() {
    request?.abort();
    request = undefined;
    clearLogin();
    if (!account?.authenticated) account = undefined;
    clearReview();
  }

  function buttons() {
    const ready = !!current();
    const busy = !!request;
    const trusted = server && server === syncServer(location.href);
    get('sync').hidden = !ready && !account;
    finish.hidden = !ready || !account || !auto.checked;
    field('login').hidden = !trusted || !ready || !!account || busy;
    field('session').hidden = !account;
    auto.disabled = busy;
    compare.hidden = !ready || !trusted || busy;
    compare.textContent = account ? 'Compare again' : 'Sign in and compare';
    field('undo').hidden = !undo || busy;
    field('actions').hidden = busy || !!pending;
    confirm.hidden = busy || !pending;
    if (!busy) cancel.textContent = 'Back to reading';
  }

  function focusStatus() {
    // A hidden submit button otherwise leaves focus on the document, with
    // the status and the way back below the fold on short touch screens.
    status.focus();
    cancel.scrollIntoView({ block: 'nearest' });
  }

  function signOut() {
    dismiss();
    account = baseline = undefined;
    agreed.clear();
    auto.checked = onOpen = false;
    buttons();
  }

  function opened(automatic) {
    dismiss();
    baseline = undo = undefined;
    modified = 0;
    estimated = false;
    onOpen = !!(automatic && account && auto.checked);
  }

  function moved() {
    undo = undefined;
    estimated = false;
    modified = Math.floor(Date.now() / 1000);
  }

  function snapshot(expected) {
    const now = current();
    if (!now || (expected && now.source !== expected.source)) throw stale;
    const bytes = now.reader.export_position(now.anchor);
    if (!bytes) throw stale;
    const local = new TextDecoder().decode(bytes);
    const key = 'sinopia:progress:' + now.reader.book_id;
    let saved;
    try { saved = localStorage.getItem(key); } catch { throw storage; }
    if (saved !== null && saved !== local) throw stale;
    if (expected && (local !== expected.local || saved !== expected.saved)) throw stale;
    return { ...now, key, saved, local, chapter: now.reader.chapter,
      document: expected?.document ?? now.source.sync_document };
  }

  function check(original, signal) {
    signal.throwIfAborted();
    if (!dialog.open || request?.signal !== signal) throw stale;
    if (original.session) {
      if (original.session !== account?.device) throw stale;
      checkOrigin(server);
    }
    const now = snapshot(original);
    if (now.reader !== original.reader) throw stale;
    return now.local;
  }

  function localPreview(fraction) {
    const now = current();
    field('local').textContent = now ? [now.source.title, describe(now.reader.chapter, now.anchor),
      Number.isFinite(fraction) && percent(fraction)].filter(Boolean).join(' · ') : '';
    field('local-passage').textContent = now?.reader.position_excerpt(now.anchor) || '';
  }

  function render({ mapping, remote }) {
    const { target, approximate, same } = mapping;
    const record = remote.record;
    localPreview(mapping.fraction);
    field('review').hidden = false;
    field('remote').textContent = !record ? 'No saved progress on BookOrbit.' :
      [percent(record.percentage), target ? describe(...target) : 'Unmapped passage',
        approximate ? 'Approximate' : target ? 'Exact' : ''].filter(Boolean).join(' · ');
    field('passage').textContent = mapping.excerpt || '';
    field('use').hidden = same || !target;
    field('use').textContent = approximate ? 'Use approximate position' : 'Use remote';
    field('push').hidden = estimated || !mapping.outgoing;
    if (approximate) return 'Only a percentage estimate is available. Check the excerpt. Upload is blocked.';
    if (same) return 'The positions match.';
    if (record && !target) return 'Cannot map this passage safely. No changes available.';
    if (estimated) return 'Read on from the estimate before sending a position.';
    if (!mapping.outgoing) return 'No exact local pointer is available to send.';
    return record ? 'The positions differ. Review before choosing.' : 'You can send the current position.';
  }

  // The active reader and durable anchor stay intact until the exact target
  // has been located and both the host and server snapshots still agree.
  async function restore(original, target, signal, verify) {
    const [chapter, byte] = target;
    let next;
    try {
      check(original, signal);
      next = layout(chapter);
      valid(next.chapter === chapter);
      for (;;) {
        check(original, signal);
        const found = seekPassage(next, byte);
        if (found !== undefined) { valid(found); break; }
        await new Promise(resolve => setTimeout(resolve, 0));
      }
      if (verify) await verify();
      check(original, signal);
      try { next.save_anchor(byte, localStorage); } catch { throw storage; }
      const ready = next;
      next = undefined;
      apply(ready, byte);
      modified = 0;
      localPreview();
    } finally {
      next?.free();
    }
  }

  async function commit(push, signal, automatic) {
    const { original, remote, mapping } = review;
    const verify = async () => {
      check(original, signal);
      const fresh = await exchange(account, original.document, signal);
      const local = check(original, signal);
      if (!mapping.confirm(push, local, remote.wire, fresh.wire)) {
        if (!automatic && remote.wire !== fresh.wire) throw remoteChanged;
        throw stale;
      }
    };
    if (push) {
      valid(!estimated && mapping.outgoing);
      await verify();
      check(original, signal);
      const timestamp = automatic ? modified : Math.floor(Date.now() / 1000);
      valid(timestamp > 0);
      baseline = undefined;
      uncertain = true;
      if (!automatic) {
        status.textContent = 'Sending to BookOrbit… Stopping now cannot undo a push.';
        cancel.textContent = 'Stop waiting and read offline';
        focusStatus();
      }
      await exchange(account, original.document, signal, {
        pointer: mapping.outgoing, fraction: mapping.fraction, timestamp,
      });
      check(original, signal);
      // A receipt alone can acknowledge a stale event without replacing the
      // server's position. Read it back through the same exact EPUB mapping.
      const after = await exchange(account, original.document, signal);
      check(original, signal);
      valid(after.record?.progress);
      const verified = original.source.sync_review(original.local, after.record.progress, after.record.percentage);
      try {
        valid(verified?.same && !verified.approximate);
      } finally {
        verified?.free();
      }
      agree(original, after.wire);
      uncertain = false;
      status.textContent = 'Push verified. BookOrbit returned the same passage.';
    } else {
      await restore(original, mapping.target, signal, verify);
      undo = { target: [original.chapter, original.anchor], estimated, after: snapshot() };
      estimated = mapping.approximate;
      if (estimated) baseline = undefined;
      else agree(undo.after, remote.wire);
      status.textContent = 'Position saved locally. You can undo it until you navigate or open another book.';
    }
    clearReview();
  }

  async function pull(mode, signal) {
    // Each login has its own device ID. Bind the review to that login
    // without retaining its credentials in the local undo snapshot.
    const original = { ...snapshot(), session: account.device };
    const remote = await exchange(account, original.document, signal);
    check(original, signal);
    account.authenticated = true;
    uncertain = false;
    const record = remote.record;
    const mapping = original.source.sync_review(original.local, record?.progress, record?.percentage);
    valid(mapping);
    review = { original, remote, mapping };
    const previous = baseline;
    baseline = undefined;
    status.textContent = render(review);
    if (mode === 'finish') {
      if (!previous || previous.wire !== remote.wire) {
        status.textContent = 'No matching opening record. Review the current positions before sending.';
        return;
      }
      if (modified && original.saved === original.local && previous.local !== original.local &&
          !estimated && mapping.outgoing) {
        status.textContent = 'Rechecking BookOrbit before sending…';
        return commit(true, signal, true);
      }
    }
    const last = agreed.get(original.document + ':' + original.key);
    const unchanged = last === undefined ? original.saved === null : original.local === last;
    if (mode === 'open' && last !== undefined && !record) {
      status.textContent = 'The previous BookOrbit save is missing. Review before sending a replacement.';
      return;
    }
    if (!record || (mapping.same && !mapping.approximate)) {
      if (record) agree(original, remote.wire);
      else baseline = { wire: remote.wire, local: original.local };
      if (mode === 'open') dialog.close();
      else if (mode === 'finish') status.textContent = 'No new position to send.';
    } else if (mode === 'open' && unchanged && !modified &&
               mapping.target && !mapping.approximate) {
      status.textContent = 'Rechecking BookOrbit before resuming…';
      await commit(false, signal, true);
      dialog.close();
    }
  }

  async function run(mode) {
    if (request || !dialog.open) return;
    const job = request = new AbortController();
    const { signal } = job;
    const login = !account;
    status.textContent = mode === 'use' ? 'Rechecking BookOrbit before replacing your local position…'
      : mode === 'push' ? 'Rechecking BookOrbit before sending…'
      : mode === 'undo' ? 'Restoring the previous local position…' : 'Checking BookOrbit…';
    buttons();
    if (mode === 'compare' || mode === 'use' || mode === 'push') {
      cancel.textContent = 'Cancel and read offline';
      focusStatus();
    }
    try {
      if (mode === 'undo') {
        const prior = undo;
        // A reflow may replace the layout without changing the saved byte.
        await restore(snapshot(prior.after), prior.target, signal);
        estimated = prior.estimated;
        baseline = undo = undefined;
        clearReview();
        status.textContent = 'Restored the previous position locally.';
      } else if (mode === 'push' || mode === 'use') {
        await commit(mode === 'push', signal, false);
      } else {
        clearReview();
        if (login) {
          valid(server);
          account = { server, user: user.value, key: sync_key(password.value), device: crypto.randomUUID() };
          clearLogin();
        }
        await pull(mode, signal);
      }
    } catch (error) {
      if (job !== request || !dialog.open) return;
      const reset = login || error === denied || error === originChanged;
      if (reset) signOut();
      baseline = undefined;
      clearReview();
      // A manual confirmation is single-use, even on a failed recheck.
      // Offer only a new comparison here, never a retry of the write.
      const transfer = mode === 'use' || mode === 'push';
      if (transfer && account && error !== storage) confirm.before(compare);
      status.textContent = error === originChanged ? 'The reader address changed. Reopen your trusted BookOrbit site to sync.'
        : uncertain && !account ? 'Push outcome unknown. Sign in again to compare before retrying.'
        : uncertain ? 'Push outcome unknown. Compare again before deciding whether to retry.'
        : error === denied && !login ? 'Sync access expired or was denied. Sign in again to compare.'
        : error === denied ? 'Sync sign-in rejected. Check your KOReader credentials.'
        : error === remoteChanged ? 'BookOrbit progress changed. Your place is unchanged. Compare again to review the latest position.'
        : error === stale ? 'The book, save or server record changed. Compare again before choosing.'
        : error === storage ? 'Browser storage unavailable. Check your local save before syncing.'
        : transfer ? 'Could not recheck BookOrbit. Your place is unchanged. Compare again before choosing.'
        : 'Could not verify BookOrbit progress. Keep reading offline or ' +
          (account ? 'choose Compare again when connected.' : 'sign in again when connected.');
      // Signing out clears the active request before the finally block.
      if (reset) focusStatus();
    } finally {
      if (job === request) {
        request = undefined;
        buttons();
        if (dialog.open) focusStatus();
      }
    }
  }

  function show(mode) {
    dismiss();
    localPreview();
    field('server').textContent = server || 'Open the reader on your trusted BookOrbit HTTPS site to sync.';
    status.textContent = uncertain ? 'A previous push may have reached BookOrbit. Compare again.'
      : current() ? '' : 'Open an EPUB to compare progress.';
    buttons();
    if (!uncertain && (mode === 'open' || mode === 'finish')) run(mode);
    else if (!field('login').hidden) user.focus();
    else if (!compare.hidden) compare.focus();
  }

  reveal.onclick = () => {
    if (dialog.open && !field('login').hidden) showPassword(password.type === 'password');
  };
  document.addEventListener('visibilitychange', () => {
    if (document.hidden && password.type === 'text') showPassword(false);
  });
  compare.onclick = () => {
    if (!account && (!/^[\x21-\x7e]{1,128}$/.test(user.value) || !password.value)) {
      showPassword(false);
      status.textContent = 'Enter a KOReader username without spaces and a password.';
      return;
    }
    run('compare');
  };
  field('login').onkeydown = event => {
    if (event.key !== 'Enter' || event.isComposing || ![user, password].includes(event.target)) return;
    event.preventDefault();
    if (event.target === user) password.focus();
    else compare.click();
  };
  field('logout').onclick = () => {
    signOut();
    status.textContent = 'Signed out. Automatic sync is off.';
    if (current()) user.focus();
    else dialog.close();
  };
  auto.onchange = buttons;
  for (const action of ['push', 'use']) field(action).onclick = () => {
    if (!dialog.open || !review || request || pending || field(action).hidden) return;
    pending = action;
    status.textContent = action === 'push'
      ? 'Set the server position to this passage as a new event now? A push has no remote undo.'
      : review.mapping.approximate ? 'Replace the local position with this approximate passage?'
        : 'Replace the local position with the reviewed BookOrbit passage?';
    confirm.textContent = action === 'push' ? 'Confirm push' : 'Confirm local restore';
    buttons();
    confirm.focus();
  };
  confirm.onclick = () => {
    if (!pending || !review || request || !dialog.open) return;
    const action = pending;
    pending = undefined;
    run(action);
  };
  field('undo').onclick = () => run('undo');
  cancel.onclick = () => {
    // Stop the request now, before the browser queues the close event.
    dismiss();
    dialog.close();
  };
  return {
    show, dismiss, signOut, opened, moved, buttons,
    shouldOpen() {
      const enabled = onOpen;
      onOpen = false;
      return enabled;
    },
  };
}
