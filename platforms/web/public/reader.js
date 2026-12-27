import { EpubCache } from './cache.mjs';
import { BookStore } from './books.mjs';
import { createLibrary, offlineSetup } from './library.mjs';
import { createShelf } from './shelf.mjs';
import { createStatistics } from './statistics.mjs';
import { createDictionary } from './dictionary.mjs';
import { Preferences, layoutChoices, layoutFlags } from './preferences.mjs';
import { createNotes } from './notes.mjs';
import { createPositionReview } from './position.mjs';
import { createSync } from './sync.mjs';
import init, { EpubBook, Reader, library_matches, library_route } from './sinopia_web.js';

const $ = id => document.getElementById(id);
const canvas = document.querySelector('canvas');
const context = canvas.getContext('2d');
const progress = $('progress');
const viewport = $('viewport');
let reader, source, total, pixels;
let chapter, anchor, restoring, storageWarned;
let size = matchMedia('(max-width: 600px)').matches ? 19 : 22;
let layoutTimer, indexJob, errorTimer;
let contact;
let loadId = 0;
const tools = $('tools');
const preferences = new Preferences({ size, spacing: '0.39', theme: 'paper' });
let activeTool, pendingOpen = false, away = false, preview = true;
const notify = message => {
  if (!tools.open) return showError(message);
  $('tool-error').hidden = false;
  $('tool-error').textContent = message;
};
const library = createLibrary({
  root: $('library-panel'), store: new BookStore(), notify, matches: library_matches,
  navigate: library_route,
  shared: [$('shared-shelf'), $('bookorbit')],
  openFile: (file, selection) => openFile(file, { selection }),
});
offlineSetup($('offline'), $('offline-status'));
const shelf = createShelf({
  get: $,
  openFile: (file, bytes, signal) => openFile(file, { bytes, signal }),
  importBook(bytes, signal) {
    // Validate the EPUB and first chapter without disturbing the live reader,
    // caches, position or statistics. Use only the publication's own identity.
    const book = new EpubBook(bytes);
    try {
      book.layout(480, 800, 24, 30, 6).free();
      const id = book.book_id;
      const name = id + '.epub';
      const file = new File([bytes], name, { type: 'application/epub+zip' });
      return library.importBook({ id, name, title: book.title || name, author: book.author, file }, signal);
    } finally {
      book.free();
    }
  },
  showLibrary: library.show,
});
const statistics = createStatistics({ root: $('statistics-panel'), notify });
// Lookup errors live with the definition and clear on a new selection.
const dictionary = createDictionary({ root: $('dictionary-panel') });
const passage = {
  get: $,
  current: () => !restoring && source instanceof EpubBook ? { source, reader, anchor } : undefined,
  layout: target => makeLayout(canvas.width, canvas.height, typeSettings(), target),
  apply(next, byte) {
    // A reviewed restore is silent, just like resuming the same EPUB.
    unsaved.delete(progressKey(next.book_id));
    cancelIndex();
    reader.free();
    reader = next;
    chapter = reader.chapter;
    anchor = byte;
    updatePages();
  },
};
const positions = createPositionReview({ ...passage, apply(next, byte) {
  sync.opened(false);
  passage.apply(next, byte);
} });
const sync = createSync({ ...passage, apply(next, byte) {
  positions.forget();
  passage.apply(next, byte);
} });

const notes = createNotes({ ...passage, paragraphGap: () => (typeSettings().paragraphGap ?? 0) / scale, apply(next, byte) {
  // Publish the jump exactly once, before presenting resets the candidate's
  // transient effects. A preview never enters this path.
  const save = next.should_save_position;
  sync.moved();
  positions.forget();
  preview = false;
  statistics.event(next, next.event);
  passage.apply(next, byte);
  if (save) savePosition(byte);
} });

function visibility() {
  const visible = !away && !document.hidden && !tools.open && $('settings').hidden && !restoring;
  if (pendingOpen && visible) {
    if (sync.shouldOpen()) return openTool('sync', 'open');
    pendingOpen = false;
    statistics.open(reader, preview);
  }
  statistics.visible(visible);
}

const panels = { library, statistics, dictionary, notes, 'import-position': positions, sync };
for (const key of Object.keys(panels)) $(key).onclick = () => openTool(key);
$('sync-finish').onclick = () => openTool('sync', 'finish');
function historyJump(forward) {
  if (!restoring && source instanceof EpubBook && source.history_target(forward)) openTool('notes', forward);
}
$('jump-back').onclick = () => historyJump(false);
$('jump-forward').onclick = () => historyJump(true);
function openTool(key, held) {
  finishDialog();
  if (tools.open || $(key).disabled) return;
  if (key === 'library' && library.route('library') !== 'library') return;
  cancelContact();
  // Library gestures and shortcuts have no focusable opener. Settings
  // shortcuts disappear. Restore focus to a visible toolbar button instead.
  if (key === 'library' || (!$('settings').hidden && !['import-position', 'sync', 'notes'].includes(key))) {
    $(key).focus();
  }
  activeTool = key;
  $('tool-error').hidden = true;
  $(key + '-panel').hidden = false;
  $('tool-title').textContent = $(key).getAttribute('aria-label');
  tools.showModal();
  settings(false);
  if (key === 'dictionary') dictionary.show(reader.content, held);
  else if (key === 'sync') sync.show(held);
  else if (key === 'notes') notes.show(held);
  else panels[key].show();
}
// Let the native dialog handle focus restoration for both Escape and the
// Close form. Other tools and the nested catalog handle their own dismissal.
function leaveLibrary(event) {
  if (activeTool !== 'library' || $('library-panel').hidden) return;
  const next = library.route('back');
  if (next !== 'resume' && next !== 'exit') event.preventDefault();
}
tools.oncancel = tools.onsubmit = leaveLibrary;
// Escape clears dialog.open before the browser delivers the close event.
// Settle that transition before processing another command or opening a tool.
function finishDialog() {
  if (tools.open || !activeTool) return;
  if (activeTool === 'library') {
    library.dismiss();
    shelf.dismiss();
  }
  if (activeTool === 'dictionary') dictionary.close();
  if (activeTool === 'statistics') statistics.dismiss();
  if (['import-position', 'sync', 'notes'].includes(activeTool)) {
    panels[activeTool].dismiss();
    $('type').focus();
  }
  $(activeTool + '-panel').hidden = true;
  activeTool = undefined;
  visibility();
}
tools.onclose = finishDialog;
tools.onclick = event => {
  if (activeTool !== 'notes' || event.target !== tools) return;
  const r = tools.getBoundingClientRect();
  if (event.clientX < r.left || event.clientX > r.right ||
      event.clientY < r.top || event.clientY > r.bottom) tools.close();
};
document.addEventListener('visibilitychange', visibility);
window.addEventListener('pagehide', () => {
  away = true;
  sync.signOut();
  if (activeTool === 'sync' || activeTool === 'notes') tools.close();
  dictionary.dispose();
  if (activeTool === 'dictionary') tools.close();
  if (activeTool === 'library' && !$('shelf-panel').hidden) {
    shelf.dismiss();
    tools.close();
  }
  if (activeTool === 'import-position') {
    positions.dismiss();
    tools.close();
  }
  statistics.close();
  pendingOpen = !!reader;
});
window.addEventListener('pageshow', () => {
  away = false;
  visibility();
});

function showError(message) {
  $('error').textContent = message;
  $('error').hidden = false;
  clearTimeout(errorTimer);
  errorTimer = setTimeout(() => $('error').hidden = true, 5000);
}

// Accessing localStorage itself can throw in restricted browser contexts.
function withProgress(action) {
  try {
    return action(window.localStorage);
  } catch (error) {
    // Free disposable text first if progress and the cache compete for quota.
    if (error.name === 'QuotaExceededError' && keepText.checked) {
      try {
        cache.persistent = false;
        keepText.checked = false;
        showError('Browser storage is full. Cleared cached text to save your place.');
        return action(window.localStorage);
      } catch { /* The progress store may still be unavailable. */ }
    }
    if (!storageWarned) showError('Local progress storage is unavailable. New positions may last only in this tab.');
    storageWarned = true;
  }
}

// Keep only the small WASM records for failed writes. An ordinary reopen
// in this tab can still resume, while restart sees the last committed turn.
const unsaved = new Map();
const progressKey = id => 'sinopia:progress:' + id;
window.addEventListener('storage', event => {
  if (event.key === null) unsaved.clear();
  else unsaved.delete(event.key);
});

function readPosition(id, load) {
  const key = progressKey(id);
  if (!unsaved.has(key)) return withProgress(load);
  showError('Resuming an unsaved position. Your next turn will try to save again.');
  return load({ getItem: name => name === key ? unsaved.get(key) : null });
}

function savePosition(byte) {
  const write = store => byte === undefined ? reader.save_progress(store) : reader.save_anchor(byte, store);
  const saved = withProgress(store => {
    write(store);
    return true;
  });
  unsaved.delete(progressKey(reader.book_id));
  if (saved) {
    storageWarned = false;
    return;
  }
  write({ setItem: (key, value) => unsaved.set(key, value) });
  if (unsaved.size > 64) unsaved.delete(unsaved.keys().next().value);
}

const exportPosition = $('export-position');
const importPosition = $('import-position');
exportPosition.onclick = () => {
  if (restoring || !(source instanceof EpubBook)) return;
  let url;
  try {
    const bytes = reader.export_position(anchor);
    if (!bytes) return showError('This position is outside the current page.');
    const link = document.createElement('a');
    url = URL.createObjectURL(new Blob([bytes], { type: 'application/octet-stream' }));
    link.href = url;
    link.download = reader.book_id + '.position';
    link.click();
  } catch {
    showError('Could not download your reading position.');
  } finally {
    if (url) setTimeout(() => URL.revokeObjectURL(url), 0);
  }
};

const keepText = $('keep-text');
let cache;
try {
  cache = new EpubCache(window.localStorage);
  keepText.checked = cache.persistent;
} catch {
  cache = new EpubCache();
  keepText.disabled = true;
}
keepText.onchange = () => {
  try {
    cache.persistent = keepText.checked;
  } catch {
    try { cache.persistent = false; } catch { /* Storage is unavailable. */ }
    keepText.checked = false;
    showError('Could not update the EPUB cache. Check browser storage settings.');
  }
};

// Gray8 already contains every glyph and line break. Map coverage to
// transparent ink so the CSS paper color can change without repagination.
function paint() {
  if (!pixels) return;
  const image = context.createImageData(canvas.width, canvas.height);
  const color = getComputedStyle(canvas).color.match(/\d+/g).map(Number);
  for (let i = 0, p = 0; i < pixels.length; i++, p += 4) {
    image.data[p] = color[0];
    image.data[p + 1] = color[1];
    image.data[p + 2] = color[2];
    image.data[p + 3] = 255 - pixels[i];
  }
  context.putImageData(image, 0, 0);
}

function controls() {
  const page = reader.page;
  if (source instanceof EpubBook) {
    $('jump-back').hidden = !source.history_target(false);
    $('jump-forward').hidden = !source.history_target(true);
    const chapters = $('chapters');
    chapters.disabled = false;
    chapters.selectedIndex = reader.chapter;
    const label = reader.chapter_title;
    chapters.selectedOptions[0].text = label;
    $('chapter-title').textContent = label;
  }
  $('back').disabled = reader.first;
  $('forward').disabled = reader.last;
  const prefix = chapter === undefined ? '' : `Ch. ${chapter + 1} · `;
  $('number').textContent = prefix + (total ? `Page ${page} of ${total}` : `Page ${page}`);
  progress.disabled = !total || total === 1;
  progress.max = total || page;
  progress.value = page;
  progress.setAttribute('aria-valuetext', $('number').textContent);
  const percent = total ? 100 * page / total : 0;
  $('percent').textContent = total ? Math.round(percent) + '%' : '…';
  progress.style.setProperty('--fill', percent + '%');
}

function draw() {
  cancelContact();
  $('frontispiece').style.visibility = reader.page === 1 ? 'visible' : 'hidden';
  pixels = reader.render_links();
  paint();
  $('content').textContent = reader.content;
  $('status').hidden = true;
  controls();
}

function cancelIndex() {
  clearTimeout(indexJob?.timer);
  indexJob = undefined;
}

// A chapter change can reuse the same reader. Check the job itself before
// touching WASM, even if a cancelled callback was already queued.
function startIndex(reflow) {
  const job = {};
  indexJob = job;
  function step() {
    if (job !== indexJob) return;
    try {
      // Allow at most eight pages per task even with a coarse browser clock.
      // A single page can still block on decoding or cache I/O.
      const deadline = performance.now() + 6;
      for (let i = 0; i < 8; i++) {
        total = reader.index_more(1);
        if (restoring) {
          present(reflow);
          if (!restoring) break;
        }
        if (total || performance.now() >= deadline) break;
      }
      if (total) controls();
      else job.timer = setTimeout(step, 0);
    } catch (error) {
      // A late CRC error stops lookahead. Keep the visible page usable.
      if (restoring) {
        anchor = reader.start;
        present(reflow);
      }
      showError(error.message);
    }
  }
  job.timer = setTimeout(step, 0);
}

function typeSettings() {
  const prefs = { size, face: $('face').value, margin: Number($('margin').value), spacing: $('spacing').value };
  // Include unset keys in the plain-text comparison after resolving book identity.
  for (const id of Object.keys(layoutChoices)) prefs[id] = Number($(id).value) || undefined;
  for (const id of layoutFlags) prefs[id] = $(id).checked || undefined;
  return prefs;
}

const scale = 2;
function makeLayout(width, height, prefs, target) {
  const { size, spacing, face, margin } = prefs;
  const gap = Math.round(size * scale * Number(spacing));
  return source instanceof EpubBook
    ? source.layout(width, height, scale * size, margin, gap, target, face, prefs)
    : new Reader(source, width, height, scale * size, margin, gap, $('frontispiece').offsetHeight * scale, face, prefs);
}

function layout(opening = false, expectedId) {
  if (source === undefined) return;
  const width = viewport.clientWidth * scale;
  const height = viewport.clientHeight * scale;
  if (!width || !height) return;
  let next, prefs;
  try {
    if (opening && source instanceof EpubBook) prefs = preferences.get(source.book_id);
    const initial = prefs ?? typeSettings();
    next = makeLayout(width, height, initial, chapter);
    if (expectedId && next.book_id !== expectedId) {
      next.free();
      return false;
    }
    if (opening && !prefs) {
      // A plain-text identity is available once the reader has decoded it.
      prefs = preferences.get(next.book_id);
      if (Object.keys(initial).some(key => prefs[key] !== initial[key])) {
        next.free();
        next = makeLayout(width, height, prefs, chapter);
      }
    }
  } catch (error) {
    showError(error.message);
    return false;
  }
  if (activeTool === 'notes') {
    tools.close();
    finishDialog();
  }
  if (prefs) applyPreferences(prefs);
  if (opening) {
    positions.forget();
    statistics.close();
    pendingOpen = true;
  }
  // A resize scheduled before this layout would replace the fresh reader
  // during an otherwise unchanged position review.
  clearTimeout(layoutTimer);
  cancelIndex();
  reader?.free();
  reader = next;
  canvas.width = width;
  canvas.height = height;
  // Only consult storage on open. Reflow preserves the original anchor
  // even when a new layout puts it halfway down the visible page.
  if (chapter !== reader.chapter) anchor = 0;
  chapter = reader.chapter;
  anchor ??= readPosition(reader.book_id, store => reader.saved_start(store)) ?? 0;
  if (!opening) updatePages(true);
  return true;
}

// The first page or a cached index may already cover the anchor. Otherwise
// keep the exact byte across resizes until a later batch can present it.
function present(reflow) {
  if (anchor !== reader.start) {
    try {
      const found = reader.restore_anchor(anchor);
      if (found === undefined) {
        restoring = true;
        return;
      }
      if (!found) anchor = reader.start;
    } catch (error) {
      anchor = reader.start;
      showError(error.message);
    }
  }
  restoring = false;
  if (reflow) {
    reader.reflowed();
    if (!pendingOpen) statistics.event(reader, reader.event);
  }
  if (!reflow || reader.needs_refresh) draw();
  $('notes').disabled = importPosition.disabled = exportPosition.disabled = !(source instanceof EpubBook);
  sync.buttons();
  $('dictionary').disabled = $('statistics').disabled = false;
  visibility();
}

function updatePages(reflow = false) {
  cancelIndex();
  total = reader.index_more(0);
  present(reflow);
  if (restoring) {
    sync.buttons();
    $('notes').disabled = importPosition.disabled = exportPosition.disabled = true;
    $('jump-back').hidden = $('jump-forward').hidden = true;
    $('dictionary').disabled = $('statistics').disabled = true;
    visibility();
    pixels = undefined;
    $('frontispiece').style.visibility = 'hidden';
    $('content').textContent = '';
    $('status').textContent = 'Finding your place…';
    $('status').hidden = false;
    $('chapters').disabled = $('back').disabled = $('forward').disabled = progress.disabled = true;
    $('number').textContent = $('percent').textContent = $('chapter-title').textContent = '';
  }
  if (!total) startIndex(reflow);
}

function openBook(book, filename, { title = '', file = null, sample = false, selection } = {}) {
  const previous = source;
  const previousAnchor = anchor;
  const previousChapter = chapter;
  source = book;
  const epub = book instanceof EpubBook;
  storageWarned = false;
  $('error').hidden = true;
  const saved = epub ? readPosition(book.book_id, store => book.saved_position(store)) : undefined;
  chapter = epub ? saved?.[0] ?? 0 : undefined;
  anchor = epub ? saved?.[1] ?? 0 : undefined;
  const front = $('frontispiece');
  const oldHidden = front.hidden;
  front.hidden = !title;
  const oldTitle = document.querySelector('h1').textContent;
  document.querySelector('h1').textContent = title;
  // Load the initial chapter before replacing the current book's controls.
  if (!layout(true, selection?.id)) {
    source = previous;
    chapter = previousChapter;
    anchor = previousAnchor;
    front.hidden = oldHidden;
    document.querySelector('h1').textContent = oldTitle;
    if (epub) book.free();
    return false;
  }
  if (previous instanceof EpubBook) previous.free();
  $('notes').hidden = $('contents').hidden = !epub;
  $('jump-back').hidden = $('jump-forward').hidden = true;
  importPosition.hidden = exportPosition.hidden = !epub;
  progress.setAttribute('aria-label', epub ? 'Go to page in chapter' : 'Go to page');
  $('chapters').replaceChildren();
  const bookTitle = epub ? book.title || filename : filename;
  const author = epub ? book.author : '';
  if (epub) {
    const chapters = book.chapters;
    chapters.forEach((label, index) => $('chapters').add(new Option(label, index)));
  }

  $('filename').textContent = [bookTitle, author].filter(Boolean).join(' — ');
  document.title = (title || bookTitle) + ' — Sinopia';
  preview = sample;
  sync.opened(epub && !sample && !selection);
  updatePages();
  library.current({ id: reader.book_id, name: filename, title: bookTitle, author, file, sample });
  return true;
}

function navigate(action) {
  finishDialog();
  if (!reader || restoring || tools.open || !$('settings').hidden) return;
  // A queued input can arrive after the visibility checkpoint. Reset any
  // native slider or chapter selection without advancing the saved passage.
  if (away || document.hidden) return controls();
  try {
    action(reader);
  } catch (error) {
    controls();
    showError(error.message);
    return;
  }
  if (reader.needs_refresh) {
    anchor = reader.start;
    if (reader.chapter !== chapter) {
      chapter = reader.chapter;
      updatePages();
    } else {
      draw();
    }
  } else {
    controls();
  }
  if (reader.event) {
    sync.moved();
    positions.forget();
    preview = false;
    statistics.event(reader, reader.event);
  }
  if (reader.should_save_position) savePosition();
}
function turn(forward) {
  navigate(book => book.turn(forward));
}

$('chapters').onchange = event => {
  navigate(book => book.go_to_chapter(event.target.selectedIndex));
};
$('back').onclick = () => turn(false);
$('forward').onclick = () => turn(true);
progress.oninput = () => {
  const page = Math.max(1, progress.valueAsNumber);
  progress.value = page;
  navigate(book => book.go_to_page(page));
};
// One primary contact on an unchanged page. The native dialog and settings
// keep browser scrolling, pinch zoom, controls and text selection.
function cancelContact() { contact = undefined; }
document.addEventListener('pointerdown', cancelContact, true);
document.addEventListener('visibilitychange', cancelContact);
window.addEventListener('blur', cancelContact);
window.addEventListener('pagehide', cancelContact);
viewport.onpointercancel = viewport.onlostpointercapture = cancelContact;
viewport.oncontextmenu = event => {
  if (event.pointerType === 'touch' || contact?.touch) event.preventDefault();
};

function point(event, rect) {
  const x = Math.floor((event.clientX - rect.left) * canvas.width / rect.width);
  const y = Math.floor((event.clientY - rect.top) * canvas.height / rect.height);
  if (x >= 0 && x < canvas.width && y >= 0 && y < canvas.height) return [x, y];
}

viewport.onpointerdown = event => {
  if (!event.isPrimary || event.button !== 0 || !reader || restoring || tools.open) return;
  if (!$('settings').hidden) return settings(false);
  const rect = canvas.getBoundingClientRect();
  const start = point(event, rect);
  if (!start) return;
  viewport.setPointerCapture(event.pointerId);
  contact = { id: event.pointerId, touch: event.pointerType === 'touch', time: event.timeStamp,
    rect, start, far: start, distance: 0 };
};

viewport.onpointermove = event => {
  if (contact?.id !== event.pointerId) return;
  const path = event.getCoalescedEvents?.();
  for (const sample of path?.length ? path : [event]) {
    const at = point(sample, contact.rect);
    if (!at) return cancelContact();
    const distance = Math.max(Math.abs(at[0] - contact.start[0]), Math.abs(at[1] - contact.start[1]));
    if (distance > contact.distance) {
      contact.distance = distance;
      contact.far = at;
    }
  }
};

viewport.onpointerup = event => {
  if (contact?.id !== event.pointerId) return;
  const { start, far, rect, time } = contact;
  cancelContact();
  if (!event.isPrimary || event.button !== 0 || restoring || tools.open || !$('settings').hidden) return;
  const now = canvas.getBoundingClientRect();
  if (['left', 'top', 'width', 'height'].some(key => now[key] !== rect[key])) return;
  const end = point(event, rect);
  if (!end) return;
  const points = new Uint16Array([...start, ...far, ...end]);
  const elapsed = Math.max(0, event.timeStamp - time);
  if (source instanceof EpubBook) {
    const note = reader.note_at(points, elapsed);
    if (note) return openTool('notes', note);
  }
  switch (reader.page_action(points, elapsed)) {
    case 'previous': return turn(false);
    case 'next': return turn(true);
    case 'library': return openTool('library');
    case 'tools': return settings(true, true);
    case 'typography': return settings(true);
    case 'lookup': {
      const word = reader.word_at(...start);
      if (word) openTool('dictionary', word);
    }
  }
};

const shortcuts = ['library', 'dictionary', 'statistics'];
function settings(open, showTools = false) {
  if (open) cancelContact();
  $('settings').hidden = !open;
  $('type').setAttribute('aria-expanded', open);
  if (open) {
    for (const key of shortcuts) $('tool-' + key).disabled = $(key).disabled;
    $('reading-help').hidden = !reader || restoring;
    $('settings').scrollTop = 0;
    if (showTools) $('tool-library').scrollIntoView({ block: 'nearest' });
  }
  visibility();
}
$('type').onclick = () => settings($('settings').hidden);
for (const key of shortcuts) $('tool-' + key).onclick = () => openTool(key);
document.addEventListener('click', event => {
  // The click synthesized after pointerup must not dismiss the new panel.
  if (!event.target.closest('#type, #settings, #viewport')) settings(false);
});
document.addEventListener('keydown', event => {
  if (tools.open) return;
  if (event.key === 'Escape' && !$('settings').hidden) {
    settings(false);
    $('type').focus();
    return;
  }
  if (event.altKey || event.ctrlKey || event.metaKey || event.target.closest('input, select, #settings')) return;
  if (!event.repeat && ['[', ']'].includes(event.key)) return historyJump(event.key === ']');
  const shortcut = { l: 'library', s: 'statistics', d: 'dictionary', p: 'notes' }[event.key.toLowerCase()];
  if (shortcut && !event.repeat) $(shortcut).click();
  if (['ArrowLeft', 'ArrowRight', 'PageUp', 'PageDown'].includes(event.key)) {
    event.preventDefault();
    turn(event.key === 'ArrowRight' || event.key === 'PageDown');
  }
});
function applyPreferences(prefs) {
  size = prefs.size;
  changeSize(0);
  $('face').value = prefs.face;
  $('margin').value = prefs.margin;
  $('spacing').value = prefs.spacing;
  for (const id of Object.keys(layoutChoices)) $(id).value = prefs[id] ?? '';
  for (const id of layoutFlags) $(id).checked = Boolean(prefs[id]);
  document.documentElement.dataset.theme = prefs.theme;
  document.querySelector('input[name=theme][value="' + prefs.theme + '"]').checked = true;
  $('per-book').checked = prefs.perBook;
  $('reset-book').hidden = !prefs.perBook;
}

function savePreferences(reflow) {
  if (!reader) return;
  const id = reader.book_id;
  if (reflow && !layout()) {
    applyPreferences(preferences.get(id));
    return;
  }
  const perBook = $('per-book').checked;
  $('reset-book').hidden = !perBook;
  if (!preferences.save(id, {
    ...typeSettings(), theme: document.documentElement.dataset.theme, perBook,
  })) showError('Settings are available for this visit only.');
}

function resetPreferences() {
  if (!reader) return;
  if (!preferences.reset(reader.book_id)) showError('Could not clear stored settings.');
  applyPreferences(preferences.get(reader.book_id));
  layout();
}
$('per-book').onchange = () => $('per-book').checked ? savePreferences(false) : resetPreferences();
$('reset-book').onclick = resetPreferences;
function changeSize(delta) {
  size = Math.min(34, Math.max(14, size + delta));
  $('size').value = size;
  $('smaller').disabled = size <= 14;
  $('larger').disabled = size >= 34;
  if (delta) savePreferences(true);
}
changeSize(0);
$('smaller').onclick = () => changeSize(-1);
$('larger').onclick = () => changeSize(1);
for (const [id, choices] of Object.entries(layoutChoices)) {
  for (const pixels of choices) $(id).append(new Option(pixels / scale + ' px', pixels));
}
$('layout-options').onchange = () => savePreferences(true);
for (const id of ['face', 'margin', 'spacing']) $(id).onchange = () => savePreferences(true);
document.querySelector('fieldset').onchange = event => {
  document.documentElement.dataset.theme = event.target.value;
  paint();
  savePreferences(false);
};

$('expand').hidden = !document.fullscreenEnabled;
$('expand').onclick = async () => {
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await document.documentElement.requestFullscreen();
  } catch {
    showError('Full screen is unavailable in this browser.');
  }
};
document.onfullscreenchange = () => {
  const active = Boolean(document.fullscreenElement);
  const label = active ? 'Exit full screen' : 'Enter full screen';
  $('expand').title = label;
  $('expand').setAttribute('aria-label', label);
  $('expand').querySelector('path').setAttribute('d', active
    ? 'M9 4v5H4m16 0h-5V4m0 16v-5h5M4 15h5v5'
    : 'M4 9V4h5m6 0h5v5m0 6v5h-5M9 20H4v-5');
};

async function openFile(file, { selection, sample = false, bytes, signal } = {}) {
  if (!file) return false;
  const id = ++loadId;
  const current = () => id === loadId && !signal?.aborted && (!selection || selection.active())
    && (!signal || (tools.open && activeTool === 'library'));
  try {
    bytes ??= new Uint8Array(await file.arrayBuffer());
    await ready;
    if (!current()) return false;
    const zip = bytes[0] === 0x50 && bytes[1] === 0x4b && bytes[2] === 3 && bytes[3] === 4;
    if (/\.epub$/i.test(file.name) || zip || file.type === 'application/epub+zip') {
      return openBook(new EpubBook(bytes, undefined, cache), file.name, { file, sample, selection });
    } else {
      const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
      if (text.includes('\0')) throw new TypeError();
      if (!text.trim()) throw new Error('This file has no readable text.');
      return openBook(text, file.name, { file, sample, selection });
    }
  } catch (error) {
    if (current() && !signal && !selection) notify(error instanceof TypeError
      ? 'Choose a UTF-8 text file or reflowable EPUB.'
      : error.message);
    return false;
  }
}
$('open').onclick = () => $('file').click();
$('file').onchange = event => {
  openFile(event.target.files[0]);
  event.target.value = '';
};
document.ondragover = event => {
  event.preventDefault();
  if (event.dataTransfer.types.includes('Files')) $('drop').hidden = false;
};
document.ondragleave = event => {
  if (!event.relatedTarget) $('drop').hidden = true;
};
document.ondrop = event => {
  event.preventDefault();
  $('drop').hidden = true;
  if (tools.open) return;
  openFile(event.dataTransfer.files[0]);
};

new ResizeObserver(() => {
  clearTimeout(layoutTimer);
  if (canvas.width !== viewport.clientWidth * scale || canvas.height !== viewport.clientHeight * scale) {
    layoutTimer = setTimeout(layout, 100);
  }
}).observe(viewport);

async function openSample() {
  const epub = new URLSearchParams(location.search).get('sample') === 'epub';
  const filename = epub ? 'the-tide-clock.epub' : 'the-tide-clock.txt';
  const response = await fetch(filename);
  if (!response.ok) throw new Error();
  if (epub) {
    const sample = await response.blob();
    if (!loadId) await openFile(new File([sample], filename), { sample: true });
  } else {
    const sample = await response.text();
    const [title, ...body] = sample.split(/\r?\n/);
    if (!loadId && source === undefined) {
      openBook(body.join('\n').trimStart(), filename, { title, sample: true });
    }
  }
}

const ready = init();
try {
  await ready;
  $('library').disabled = false;
  try {
    await openSample();
  } catch { /* The optional sample can be missing even when WASM is ready. */ }
  if (!reader) {
    $('filename').textContent = 'No book open';
    $('status').textContent = 'Sample unavailable. Choose Library for saved books or Open file to read a local copy.';
  }
} catch {
  $('status').textContent = 'Could not load the reader. Check the web build and reload.';
}
