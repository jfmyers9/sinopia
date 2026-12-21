import { ReadingStatistics, SavedStatistics } from './sinopia_web.js';

const dayMs = 86_400_000;
const keyPrefix = 'sinopia:statistics:v1:';

// Date labels follow local time. Only the monotonic clock grants reading time.
function sample() {
  const tick = performance.now();
  const wall = Date.now();
  const local = new Date(wall);
  if (!Number.isFinite(local.getTime())) return { tick };
  const day = Math.floor((wall - local.getTimezoneOffset() * 60_000) / dayMs);
  const midnight = local.setHours(24, 0, 0, 0);
  return { tick, wall, day, midnight };
}

function duration(ms) {
  const seconds = Math.floor(ms / 1000);
  if (!seconds && ms) return '< 1s';
  const minutes = Math.floor(seconds / 60);
  if (!minutes) return seconds + 's';
  if (minutes < 60) return minutes + 'm ' + seconds % 60 + 's';
  return Math.floor(minutes / 60) + 'h ' + minutes % 60 + 'm';
}

function totals([sessions, turns, active, undated, ...week], average) {
  return { sessions, turns, active, undated, week, average };
}

// Only saved snapshots contribute. Never add the live reader a second time.
// A task checks at most 16 keys and decodes at most one bounded history.
function scanSaved(today, done) {
  const seen = new Set();
  let aggregate = new SavedStatistics(today);
  let timer, length, index = 0, damaged = 0;

  function cancel() {
    clearTimeout(timer);
    aggregate?.free();
    aggregate = undefined;
  }

  function step() {
    if (!aggregate) return;
    let result;
    try {
      const store = localStorage;
      length ??= store.length;
      if (store.length !== length) {
        result = { error: 'Browser storage changed during the scan. Try again.' };
      } else {
        const end = Math.min(length, index + 16);
        while (index < end) {
          const key = store.key(index++);
          if (!key?.startsWith(keyPrefix)) continue;
          if (key.length !== keyPrefix.length + 16) {
            damaged++;
            continue;
          }
          const id = key.slice(keyPrefix.length);
          if (seen.has(id)) continue;
          seen.add(id);
          const data = store.getItem(key);
          if (!data || data.length > ReadingStatistics.max_length() || !aggregate.push(id, data)) damaged++;
          break;
        }
        if (index < length) {
          timer = setTimeout(step, 0);
          return;
        }
        result = { books: aggregate.books, damaged,
          ...totals(aggregate.summary(), aggregate.average_session_ms()) };
      }
    } catch {
      result = { error: 'Saved history is unavailable. Check browser storage access and try again.' };
    }
    cancel();
    done(result);
  }

  timer = setTimeout(step, 0);
  return cancel;
}

function render(root, today, { book, session, hasUnsaved }) {
  const element = (tag, label) => {
    const node = root.ownerDocument.createElement(tag);
    if (label !== undefined) node.textContent = label;
    return node;
  };
  const panel = element('div');
  panel.className = 'reading-stats';
  root.replaceChildren(panel);
  const controls = element('div');
  controls.className = 'stats-views';
  controls.setAttribute('role', 'group');
  controls.setAttribute('aria-label', 'Statistics view');
  const body = element('div');
  body.setAttribute('aria-live', 'polite');
  panel.append(controls, body);
  let cancel;
  function stop() {
    cancel?.();
    cancel = undefined;
  }

  function select(index) {
    stop();
    buttons.forEach((button, i) => button.setAttribute('aria-pressed', String(index === i)));
    body.replaceChildren();
    if (index === 2) {
      body.append(element('p', 'Reading saved history…'));
      cancel = scanSaved(today, result => {
        cancel = undefined;
        body.replaceChildren();
        if (hasUnsaved) body.append(element('p', 'Some activity is only in memory and is excluded from saved totals.'));
        if (result.error) {
          body.append(element('p', result.error));
          const retry = element('button', 'Retry');
          retry.type = 'button';
          retry.onclick = () => {
            buttons[index].focus();
            select(index);
          };
          body.append(retry);
          return;
        }
        if (result.damaged) body.append(element('p', 'Damaged or oversized history was skipped in '
          + result.damaged + (result.damaged === 1 ? ' entry.' : ' entries.')));
        renderTotals(body, element, today, result);
        body.append(element('small', 'Saved history only, including removed books. Up to 64 sessions per book.'));
      });
      return;
    }
    if (!book) {
      body.append(element('p', 'Open a book to see reading statistics.'));
      return;
    }
    if (book.unsaved) body.append(element('p', 'Reading statistics are only in memory.'));
    if (index === 0 && book.damaged) body.append(element('p', 'Damaged reading records were skipped.'));
    renderTotals(body, element, today, index === 0 ? book : session);
    const scope = index === 0 ? 'Latest 64 sessions for this book.' : 'Since opening this book.';
    body.append(element('small', scope + ' Hidden time is excluded. Idle time is capped at five minutes.'));
  }

  const buttons = ['This book', 'Session', 'All books'].map((label, i) => {
    const button = element('button', label);
    button.type = 'button';
    button.onclick = () => select(i);
    controls.append(button);
    return button;
  });
  select(0);
  return stop;
}

function renderTotals(panel, element, today, { sessions, turns, active, undated, week, average, books }) {
  const totals = element('dl');
  function pair(label, value) {
    const row = element('div');
    row.append(element('dt', label), element('dd', value));
    totals.append(row);
  }
  if (books !== undefined) pair('Books', books);
  pair('Active time', duration(active));
  pair('Page turns', turns);
  if (sessions !== undefined) {
    pair('Sessions', sessions);
    pair('Average session', average === undefined ? '—' : duration(average));
    pair('Today', week.length ? duration(week[0]) : 'Unavailable');
    pair('Undated', duration(undated));
  }
  panel.append(totals);

  if (week?.length) {
    const heading = element('h3', 'Last 7 days');
    heading.append(element('span', duration(week.reduce((a, b) => a + b, 0))));
    const list = element('ol');
    const dates = new Intl.DateTimeFormat(undefined, { weekday: 'short', month: 'short', day: 'numeric', timeZone: 'UTC' });
    const peak = Math.max(1, ...week);
    week.forEach((ms, i) => {
      const date = new Date((today - i) * dayMs);
      const label = element('time', dates.format(date));
      label.dateTime = date.toISOString().slice(0, 10);
      const row = element('li');
      const track = element('span');
      track.setAttribute('aria-hidden', 'true');
      const bar = element('span');
      bar.style.width = (ms / peak * 100) + '%';
      track.append(bar);
      row.append(label, track, element('strong', duration(ms)));
      list.append(row);
    });
    panel.append(heading, list);
  }
}

// The owner supplies effective visibility (all dialogs and the document)
// and calls close before a switch or pagehide. No Reader survives a call.
export function createStatistics({ root, notify }) {
  let current, stopView;
  let visible = !globalThis.document?.hidden;
  let warned = false;
  // Keep recent unsaved snapshots across switches even when storage is denied.
  const fallback = new Map();

  function warn() {
    if (!warned) notify('Reading statistics could not be saved. You can still read.');
    warned = true;
  }

  function save() {
    const { key, stats } = current;
    let data;
    try {
      data = stats.checkpoint();
      if (!data) return;
      // Do not overwrite a different tab's snapshot or an unreadable history.
      if (localStorage.getItem(key) !== (current.base ?? null)) throw new Error('History changed');
      localStorage.setItem(key, data);
      current.base = data;
      current.unsaved = false;
      fallback.delete(key);
    } catch {
      current.unsaved = true;
      if (data) {
        fallback.delete(key);
        fallback.set(key, { base: current.base, data });
        if (fallback.size > 8) fallback.delete(fallback.keys().next().value);
      }
      warn();
    }
  }

  function clock() {
    const now = sample();
    const { previous, start, stats } = current;
    const gap = now.tick - previous.tick;
    // Split at the first midnight only. All later days are beyond the idle cap.
    // A wall-clock correction instead relabels subsequent intervals.
    if (now.day > previous.day && Math.abs(now.wall - previous.wall - gap) <= 1000) {
      const boundary = previous.tick + previous.midnight - previous.wall;
      if (boundary <= now.tick) stats.lifecycle('Clock', boundary - start, previous.day + 1);
    }
    current.previous = now;
    return [now.tick - start, now.day];
  }

  function dismiss() {
    stopView?.();
    stopView = undefined;
  }

  function close() {
    dismiss();
    if (!current) return;
    current.stats.lifecycle('Close', ...clock());
    save();
    current.stats.free();
    current = undefined;
  }

  // An automatically displayed sample starts paused until a visible turn
  // or jump. A user opening the same book explicitly starts immediately.
  function open(reader, preview = false) {
    const key = keyPrefix + reader.book_id;
    if (current?.key === key && (!current.preview || preview)) return;
    close();
    const pending = fallback.get(key);
    const now = sample();
    let stats, base;
    try {
      base = pending ? pending.base : localStorage.getItem(key);
      const data = pending?.data ?? base ?? '';
      if (data.length > ReadingStatistics.max_length()) throw new Error('History too large');
      stats = new ReadingStatistics(reader, data, now.day);
    } catch {
      base = undefined;
      stats = new ReadingStatistics(reader, '', now.day);
      warn();
    }
    if (stats.damaged) notify('Some damaged reading statistics were skipped.');
    current = { key, stats, base, preview, start: now.tick, previous: now, unsaved: !!pending || base === undefined };
    if (!visible || preview) stats.lifecycle('Hidden', 0, now.day);
  }

  function event(reader, cause) {
    if (!current || !['Turn', 'Jump', 'Reflow'].includes(cause) ||
        keyPrefix + reader.book_id !== current.key) return;
    if (cause !== 'Reflow' && reader.event !== cause) return;
    const time = clock();
    if (visible && current.preview && cause !== 'Reflow') {
      current.preview = false;
      current.stats.lifecycle('Shown', ...time);
    }
    current.stats.navigate(reader, cause, ...time);
    if (cause !== 'Reflow' && visible) save();
  }

  return {
    open, event, close, dismiss,
    visible(shown) {
      if (visible === shown) return;
      visible = shown;
      if (!current || current.preview) return;
      current.stats.lifecycle(shown ? 'Shown' : 'Hidden', ...clock());
      if (!shown) save();
    },
    show() {
      dismiss();
      if (!current) {
        stopView = render(root, sample().day, { hasUnsaved: fallback.size > 0 });
        return;
      }
      const [ms, day] = clock();
      current.stats.lifecycle('Clock', ms, day);
      const { stats, unsaved } = current;
      const [turns, active] = stats.session_summary();
      const book = { ...totals(stats.summary(day), stats.average_session_ms()), damaged: stats.damaged, unsaved };
      stopView = render(root, day, { book, session: { turns, active }, hasUnsaved: unsaved || fallback.size > 0 });
    },
  };
}
