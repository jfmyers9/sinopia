import { ReadingStatistics } from './sinopia_web.js';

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

function render(root, values, today, unsaved) {
  const element = (tag, label) => {
    const node = root.ownerDocument.createElement(tag);
    if (label !== undefined) node.textContent = label;
    return node;
  };
  const panel = element('div');
  panel.className = 'reading-stats';
  root.replaceChildren(panel);
  if (!values) {
    panel.append(element('p', 'Open a book to see reading statistics.'));
    return;
  }

  const [sessions, turns, active, undated, ...week] = values;
  const totals = element('dl');
  for (const [label, value] of [
    ['Active time', duration(active)], ['Page turns', turns], ['Sessions', sessions],
    ['Today', week.length ? duration(week[0]) : 'Unavailable'], ['Undated', duration(undated)],
  ]) {
    const pair = element('div');
    pair.append(element('dt', label), element('dd', value));
    totals.append(pair);
  }
  panel.append(totals);

  if (week.length) {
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
  if (unsaved) panel.append(element('p', 'Reading statistics are only in memory.'));
  panel.append(element('small', 'Latest 64 sessions for this book. Hidden time is excluded. Idle time is capped at five minutes.'));
}

// The owner supplies effective visibility (all dialogs and the document)
// and calls close before a switch or pagehide. No Reader survives a call.
export function createStatistics({ root, notify }) {
  let current;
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

  function close() {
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
    open, event, close,
    visible(shown) {
      if (visible === shown) return;
      visible = shown;
      if (!current || current.preview) return;
      current.stats.lifecycle(shown ? 'Shown' : 'Hidden', ...clock());
      if (!shown) save();
    },
    show() {
      if (!current) return render(root);
      const [ms, day] = clock();
      current.stats.lifecycle('Clock', ms, day);
      render(root, current.stats.summary(day), day, current.unsaved);
    },
  };
}
