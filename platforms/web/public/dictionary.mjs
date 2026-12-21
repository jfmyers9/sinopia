import { DictionaryImport } from './sinopia_web.js';

const limits = { ifo: 8192, idx: 8 * 1024 * 1024, dict: 32 * 1024 * 1024 };
const chunkSize = 256 * 1024;
const maxSources = 4;
const maxBytes = 64 * 1024 * 1024;

function checkFiles(files) {
  const instructions = 'Choose the matching .ifo, .idx and .dict files together.';
  if (files.length !== 3) throw Error(instructions);
  const parts = new Map();
  let name;
  for (const file of files) {
    const match = /^(.+)\.(ifo|idx|dict)$/i.exec(file.name);
    if (!match || (name !== undefined && name !== match[1])) throw Error(instructions);
    name = match[1];
    const type = match[2].toLowerCase();
    if (parts.has(type)) throw Error(instructions);
    if (!Number.isSafeInteger(file.size) || file.size <= 0) throw Error('Each file must contain data.');
    if (file.size > limits[type]) {
      throw Error('File too large. Limits are 8 KiB for .ifo, 8 MiB for .idx and 32 MiB for .dict.');
    }
    parts.set(type, file);
  }
  return { name, metadata: parts.get('ifo'), index: parts.get('idx'), data: parts.get('dict') };
}

async function read(file, offset, length) {
  const bytes = new Uint8Array(await file.slice(offset, offset + length).arrayBuffer());
  if (bytes.length !== length) throw Error('Incomplete dictionary file. Choose the files again.');
  return bytes;
}

function* pageWords(text, held) {
  // Rust hit testing uses the reader's Unicode boundaries. Preserve that
  // exact word even where the browser segments the same line differently.
  if (held) yield held;
  if (typeof Intl.Segmenter === 'function') {
    const words = new Intl.Segmenter(undefined, { granularity: 'word' });
    for (const part of words.segment(text)) {
      if (part.isWordLike) yield part.segment;
    }
  } else {
    for (const match of text.matchAll(/[\p{L}\p{N}][\p{L}\p{N}\p{M}]*(?:['’][\p{L}\p{N}\p{M}]+)*/gu)) {
      yield match[0];
    }
  }
}

export function createDictionary({ root, notify }) {
  const element = (tag, text = '') => {
    const node = root.ownerDocument.createElement(tag);
    node.textContent = text;
    return node;
  };
  root.classList.add('dictionary');
  const picker = element('input');
  picker.type = 'file';
  picker.accept = '.ifo,.idx,.dict';
  picker.multiple = true;
  picker.hidden = true;
  const button = text => {
    const node = element('button', text);
    node.type = 'button';
    return node;
  };
  const choose = button('Choose files');
  const replace = button('Replace files');
  const remove = button('Remove');
  remove.setAttribute('aria-label', 'Remove dictionary');
  const stop = button('Cancel import');
  const actions = element('div');
  actions.className = 'dictionary-actions';
  actions.append(choose, replace, remove, stop, picker);
  const status = element('span');
  status.setAttribute('role', 'status');
  const hint = element('p', 'Select matching .ifo, .idx and .dict files together. Up to four dictionaries, 64 MiB total, in this tab only.');
  const label = element('label', 'Word on this page');
  const words = element('select');
  label.append(words);
  const lookup = button('Look up');
  const controls = element('div');
  controls.className = 'dictionary-controls';
  controls.append(label, lookup);
  const source = element('label', 'Dictionary source');
  source.className = 'dictionary-source';
  const sources = element('select');
  source.append(sources);
  const result = element('div');
  result.className = 'dictionary-result';
  result.setAttribute('role', 'status');
  result.tabIndex = 0;
  root.append(source, actions, hint, status, controls, result);

  const sets = [];
  const dialog = root.closest?.('dialog');
  let selected = 0, replacing = false, pending, lookupAfterLoad = false;

  function clearResult() {
    status.textContent = '';
    result.textContent = words.length ? '' : 'No searchable words on this page.';
    result.scrollTop = 0;
  }

  function update() {
    const active = sets[selected];
    source.hidden = !active;
    sources.disabled = !!pending;
    choose.textContent = active ? 'Add dictionary' : 'Choose files';
    choose.disabled = sets.length >= maxSources;
    replace.hidden = remove.hidden = !active || !!pending;
    choose.hidden = !!pending;
    stop.hidden = !pending;
    status.textContent = pending ? 'Reading files…' : '';
    words.disabled = !words.length || !!pending;
    lookup.disabled = !active || words.disabled;
    result.setAttribute('aria-label', active ? 'Definition from ' + (selected + 1) + ' · ' + active.name : 'Definition');
  }

  function listSources() {
    sources.replaceChildren();
    sets.forEach(({ name }, i) => {
      const option = element('option', (i + 1) + ' · ' + name);
      option.value = String(i);
      sources.append(option);
    });
    sources.value = String(selected);
  }

  function cancel() {
    pending?.job?.free();
    pending = undefined;
  }

  function current(request) {
    return request === pending && dialog?.open !== false;
  }

  function pick(overwrite) {
    replacing = overwrite;
    picker.click();
  }

  choose.onclick = () => pick(false);
  replace.onclick = () => pick(true);
  picker.oncancel = () => { replacing = false; };
  picker.onchange = async () => {
    const target = replacing ? selected : sets.length;
    replacing = false;
    if (!picker.files.length || root.hidden || dialog?.open === false) return;
    cancel();
    const request = {};
    pending = request;
    clearResult();
    const focused = root.ownerDocument.activeElement;
    update();
    if (focused === choose || focused === replace) stop.focus();
    try {
      const { name, metadata, index, data } = checkFiles(picker.files);
      picker.value = '';
      if (target >= maxSources) throw Error('Remove or replace a dictionary first.');
      // The old source stays live throughout validation, including replacement.
      // Check the entire reservation before reading a single file.
      const bytes = metadata.size + index.size + data.size;
      if (sets.reduce((total, set) => total + set.bytes, bytes) > maxBytes) {
        throw Error('The 64 MiB limit includes loaded dictionaries and the new files. Remove a dictionary first.');
      }
      const info = await read(metadata, 0, metadata.size);
      if (!current(request)) return;
      request.job = new DictionaryImport(info, index.size, data.size);
      for (const file of [index, data]) {
        for (let offset = 0; offset < file.size; offset += chunkSize) {
          const chunk = await read(file, offset, Math.min(chunkSize, file.size - offset));
          if (!current(request)) return;
          request.job.append(chunk);
        }
      }
      status.textContent = 'Checking index…';
      while (current(request)) {
        const dictionary = request.job.step();
        if (dictionary) {
          sets[target]?.dictionary.free();
          sets[target] = { name, bytes, dictionary };
          selected = target;
          listSources();
          request.loaded = true;
          return;
        }
        // Each WASM call validates at most 1,024 records.
        await new Promise(resolve => setTimeout(resolve, 0));
      }
    } catch (error) {
      if (!current(request)) return;
      const message = error.message || 'Could not read the dictionary.';
      result.textContent = message;
      notify?.(message);
    } finally {
      if (request === pending) {
        const restoreFocus = root.ownerDocument.activeElement === stop;
        picker.value = '';
        cancel();
        update();
        if (request.loaded && lookupAfterLoad) {
          lookupAfterLoad = false;
          lookup.click();
        }
        if (restoreFocus) (sets.length ? sources : choose).focus();
      }
    }
  };

  stop.onclick = () => {
    cancel();
    update();
    (sets.length ? sources : choose).focus();
    status.textContent = 'Import cancelled.';
  };
  sources.onchange = () => {
    selected = Number(sources.value);
    clearResult();
    update();
  };
  remove.onclick = () => {
    sets.splice(selected, 1)[0].dictionary.free();
    selected = Math.max(0, Math.min(selected, sets.length - 1));
    listSources();
    clearResult();
    update();
    (sets.length ? sources : choose).focus();
  };

  words.onchange = () => {
    lookupAfterLoad = false;
    clearResult();
  };
  lookup.onclick = () => {
    const active = sets[selected];
    if (pending || !active || !words.value) return;
    status.textContent = '';
    try {
      result.textContent = active.dictionary.lookup(words.value) ?? 'No definition found.';
    } catch (error) {
      result.textContent = error.message;
      notify?.(error.message);
    }
    result.scrollTop = 0;
  };

  function close() {
    cancel();
    lookupAfterLoad = false;
    replacing = false;
    picker.value = '';
    words.replaceChildren();
    result.textContent = '';
    update();
  }

  function dispose() {
    for (const set of sets) set.dictionary.free();
    sets.length = 0;
    selected = 0;
    listSources();
    close();
  }

  function show(text, held) {
    close();
    const seen = new Set();
    const encoder = new TextEncoder();
    for (const word of pageWords(text, held)) {
      if (seen.has(word) || word.length > 255 || encoder.encode(word).length > 255) continue;
      seen.add(word);
      const option = element('option', word);
      option.value = word;
      words.append(option);
    }
    clearResult();
    update();
    if (held && seen.has(held)) {
      words.value = held;
      if (sets.length) lookup.click();
      else lookupAfterLoad = true;
    } else if (held) {
      result.textContent = 'This word is too long to look up.';
    }
  }

  return { show, close, dispose };
}
