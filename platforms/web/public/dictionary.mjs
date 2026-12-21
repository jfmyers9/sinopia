import { DictionaryImport } from './sinopia_web.js';

const limits = { ifo: 8192, idx: 8 * 1024 * 1024, dict: 32 * 1024 * 1024 };
const chunkSize = 256 * 1024;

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

function* pageWords(text) {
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
  const choose = element('button', 'Choose files');
  choose.type = 'button';
  choose.onclick = () => picker.click();
  const source = element('div');
  source.className = 'dictionary-source';
  const status = element('span');
  status.setAttribute('role', 'status');
  source.append(status, choose, picker);
  const hint = element('p', 'Select the matching .ifo, .idx and .dict files together. They stay in this tab.');
  const label = element('label', 'Word on this page');
  const words = element('select');
  label.append(words);
  const lookup = element('button', 'Look up');
  lookup.type = 'button';
  const controls = element('div');
  controls.className = 'dictionary-controls';
  controls.append(label, lookup);
  const result = element('div');
  result.className = 'dictionary-result';
  result.setAttribute('role', 'status');
  result.tabIndex = 0;
  root.append(source, hint, controls, result);

  let active, pending;
  function clearResult() {
    result.textContent = words.length ? '' : 'No searchable words on this page.';
  }

  function update() {
    status.textContent = active?.name ?? 'Local StarDict dictionary';
    choose.textContent = active ? 'Replace files' : 'Choose files';
    words.disabled = !words.length;
    lookup.disabled = !active || words.disabled;
  }

  function cancel() {
    pending?.job?.free();
    pending = undefined;
  }

  picker.onchange = async () => {
    if (!picker.files.length) return;
    cancel();
    const request = {};
    pending = request;
    try {
      const { name, metadata, index, data } = checkFiles(picker.files);
      picker.value = '';
      lookup.disabled = true;
      clearResult();
      status.textContent = 'Reading files…';
      const bytes = await read(metadata, 0, metadata.size);
      if (request !== pending) return;
      request.job = new DictionaryImport(bytes, index.size, data.size);
      for (const file of [index, data]) {
        for (let offset = 0; offset < file.size; offset += chunkSize) {
          const chunk = await read(file, offset, Math.min(chunkSize, file.size - offset));
          if (request !== pending) return;
          request.job.append(chunk);
        }
      }
      status.textContent = 'Checking index…';
      while (request === pending) {
        const dictionary = request.job.step();
        if (dictionary) {
          active?.dictionary.free();
          active = { name, dictionary };
          clearResult();
          return;
        }
        // Each WASM call validates at most 1,024 records. Allow close or
        // replacement input to run before starting the next batch.
        await new Promise(resolve => setTimeout(resolve, 0));
      }
    } catch (error) {
      if (request !== pending) return;
      const message = error.message || 'Could not read the dictionary.';
      result.textContent = message;
      notify(message);
    } finally {
      if (request === pending) {
        picker.value = '';
        cancel();
        update();
      }
    }
  };

  words.onchange = clearResult;
  lookup.onclick = () => {
    if (!active || !words.value) return;
    try {
      result.textContent = active.dictionary.lookup(words.value) ?? 'No definition found.';
    } catch (error) {
      result.textContent = error.message;
      notify(error.message);
    }
    result.scrollTop = 0;
  };

  function close() {
    cancel();
    picker.value = '';
    words.replaceChildren();
    result.textContent = '';
    update();
  }

  function show(text) {
    close();
    const seen = new Set();
    const encoder = new TextEncoder();
    for (const word of pageWords(text)) {
      if (seen.has(word) || word.length > 255 || encoder.encode(word).length > 255) continue;
      seen.add(word);
      const option = element('option', word);
      option.value = word;
      words.append(option);
    }
    clearResult();
    update();
  }

  return { show, close };
}
