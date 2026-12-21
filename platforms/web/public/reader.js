import { EpubCache } from './cache.mjs';
import init, { EpubBook, Reader } from './sinopia_web.js';

const $ = id => document.getElementById(id);
const canvas = document.querySelector('canvas');
const context = canvas.getContext('2d');
const progress = $('progress');
const viewport = $('viewport');
let reader, source, total, pixels;
let chapter, anchor, restoring, storageWarned;
let size = matchMedia('(max-width: 600px)').matches ? 19 : 22;
let layoutTimer, indexJob, errorTimer;
let loadId = 0;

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
    if (!storageWarned) showError('Local progress storage is unavailable. You can still read.');
    storageWarned = true;
  }
}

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
  $('frontispiece').style.visibility = reader.page === 1 ? 'visible' : 'hidden';
  pixels = reader.render();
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

function layout(opening = false) {
  if (source === undefined) return;
  const scale = 2;
  const width = viewport.clientWidth * scale;
  const height = viewport.clientHeight * scale;
  if (!width || !height) return;
  const gap = Math.round(size * scale * Number($('spacing').value));
  let next;
  try {
    const inset = $('frontispiece').offsetHeight * scale;
    next = source instanceof EpubBook
      ? source.layout(width, height, scale * size, 2, gap, chapter)
      : new Reader(source, width, height, scale * size, 2, gap, inset);
  } catch (error) {
    showError(error.message);
    return;
  }
  cancelIndex();
  reader?.free();
  reader = next;
  canvas.width = width;
  canvas.height = height;
  // Only consult storage on open. Reflow preserves the original anchor
  // even when a new layout puts it halfway down the visible page.
  if (chapter !== reader.chapter) anchor = 0;
  chapter = reader.chapter;
  anchor ??= withProgress(store => reader.saved_start(store)) ?? 0;
  if (!opening) updatePages(true);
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
  if (reflow) reader.reflowed();
  if (!reflow || reader.needs_refresh) draw();
}

function updatePages(reflow = false) {
  cancelIndex();
  total = reader.index_more(0);
  present(reflow);
  if (restoring) {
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

function openBook(book, filename, title = '') {
  const previous = source;
  const previousAnchor = anchor;
  const previousChapter = chapter;
  source = book;
  const epub = book instanceof EpubBook;
  storageWarned = false;
  $('error').hidden = true;
  const saved = epub ? withProgress(store => book.saved_position(store)) : undefined;
  chapter = epub ? saved?.[0] ?? 0 : undefined;
  anchor = epub ? saved?.[1] ?? 0 : undefined;
  const front = $('frontispiece');
  const oldHidden = front.hidden;
  front.hidden = !title;
  const oldTitle = document.querySelector('h1').textContent;
  document.querySelector('h1').textContent = title;
  // Load the initial chapter before replacing the current book's controls.
  const oldReader = reader;
  layout(true);
  if (reader === oldReader) {
    source = previous;
    chapter = previousChapter;
    anchor = previousAnchor;
    front.hidden = oldHidden;
    document.querySelector('h1').textContent = oldTitle;
    if (epub) book.free();
    return;
  }
  if (previous instanceof EpubBook) previous.free();
  $('contents').hidden = !epub;
  progress.setAttribute('aria-label', epub ? 'Go to page in chapter' : 'Go to page');
  $('chapters').replaceChildren();
  let label = filename;
  if (epub) {
    const chapters = book.chapters;
    chapters.forEach((label, index) => $('chapters').add(new Option(label, index)));
    label = [book.title || filename, book.author].filter(Boolean).join(' — ');
  }

  $('filename').textContent = label;
  document.title = ((epub ? book.title : title) || filename) + ' — Sinopia';
  updatePages();
}

function navigate(action) {
  if (!reader || restoring) return;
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
  if (reader.should_save_position) withProgress(store => reader.save_progress(store));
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
let touchX;
viewport.onpointerdown = event => { touchX = event.clientX; };
viewport.onpointercancel = () => { touchX = undefined; };
viewport.onpointerup = event => {
  if (touchX === undefined || event.button !== 0 || !event.isPrimary) return;
  const dx = event.clientX - touchX;
  touchX = undefined;
  if (Math.abs(dx) > 40) turn(dx < 0);
  else if (Math.abs(dx) < 8) turn(event.clientX > viewport.getBoundingClientRect().left + viewport.clientWidth / 2);
};

function settings(open) {
  $('settings').hidden = !open;
  $('type').setAttribute('aria-expanded', open);
}
$('type').onclick = () => settings($('settings').hidden);
document.addEventListener('click', event => {
  if (!event.target.closest('#type, #settings')) settings(false);
});
document.addEventListener('keydown', event => {
  if (event.key === 'Escape') settings(false);
  if (event.altKey || event.ctrlKey || event.metaKey || event.target.closest('input, select, #settings')) return;
  if (['ArrowLeft', 'ArrowRight', 'PageUp', 'PageDown'].includes(event.key)) {
    event.preventDefault();
    turn(event.key === 'ArrowRight' || event.key === 'PageDown');
  }
});
function changeSize(delta) {
  size = Math.min(34, Math.max(14, size + delta));
  $('size').value = size;
  $('smaller').disabled = size <= 14;
  $('larger').disabled = size >= 34;
  if (delta) layout();
}
changeSize(0);
$('smaller').onclick = () => changeSize(-1);
$('larger').onclick = () => changeSize(1);
$('spacing').onchange = () => layout();
document.querySelector('fieldset').onchange = event => {
  document.documentElement.dataset.theme = event.target.value;
  paint();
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

async function openFile(file) {
  if (!file) return;
  const id = ++loadId;
  try {
    const bytes = new Uint8Array(await file.arrayBuffer());
    await ready;
    if (id !== loadId) return;
    const zip = bytes[0] === 0x50 && bytes[1] === 0x4b && bytes[2] === 3 && bytes[3] === 4;
    if (/\.epub$/i.test(file.name) || zip || file.type === 'application/epub+zip') {
      openBook(new EpubBook(bytes, undefined, cache), file.name);
    } else {
      const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
      if (text.includes('\0')) throw new TypeError();
      if (!text.trim()) return showError('This file has no readable text.');
      openBook(text, file.name);
    }
  } catch (error) {
    if (id === loadId) showError(error instanceof TypeError
      ? 'Choose a UTF-8 text file or reflowable EPUB.'
      : error.message);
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
  openFile(event.dataTransfer.files[0]);
};

new ResizeObserver(() => {
  clearTimeout(layoutTimer);
  if (canvas.width !== viewport.clientWidth * 2 || canvas.height !== viewport.clientHeight * 2) {
    layoutTimer = setTimeout(layout, 100);
  }
}).observe(viewport);

const ready = init();
try {
  await ready;
  const epub = new URLSearchParams(location.search).get('sample') === 'epub';
  const filename = epub ? 'the-tide-clock.epub' : 'the-tide-clock.txt';
  const response = await fetch(filename);
  if (!response.ok) throw new Error();
  if (epub) {
    const sample = await response.blob();
    if (!loadId) await openFile(new File([sample], filename));
  } else {
    const sample = await response.text();
    const [title, ...body] = sample.split(/\r?\n/);
    if (source === undefined) openBook(body.join('\n').trimStart(), filename, title);
  }
} catch {
  $('status').textContent = 'Could not load the reader. Check the web build and reload.';
}
