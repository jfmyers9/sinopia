// Share the same bounded, silent restore with BookOrbit review. Return
// undefined while the caller can still cancel between index batches.
export function seekPassage(reader, byte) {
  const deadline = performance.now() + 6;
  for (let count = 0; count < 8; count++) {
    const found = reader.restore_anchor(byte);
    if (found !== undefined) return found;
    reader.index_more(1);
    if (performance.now() >= deadline) break;
  }
}

// The active reader stays untouched until the candidate's exact anchor has
// been saved. A review owns at most one additional layout of the shared EPUB.
export function createPositionReview({ get, current, layout, apply }) {
  const dialog = get('tools');
  const choose = get('position-choose');
  const file = get('position-file');
  const confirm = get('position-apply');
  const undo = get('position-undo');
  const status = get('position-status');
  const preview = get('position-preview');
  const invalid = 'This position is invalid for the open EPUB.';
  const stale = 'Your book, layout or saved position changed. Close this review and reopen the book.';
  let snapshot, job, previous;

  function discard() {
    if (job) {
      clearTimeout(job.timer);
      job.reader?.free();
      job = undefined;
    }
    confirm.disabled = true;
    preview.hidden = true;
  }

  function dismiss() {
    discard();
    snapshot = undefined;
    file.value = '';
  }

  function fail(message) {
    discard();
    status.textContent = message;
  }

  function describe(reader, byte) {
    return 'Chapter ' + (reader.chapter + 1) + ' · ' + reader.chapter_title + ' · Byte ' + byte;
  }

  function show() {
    dismiss();
    status.textContent = '';
    choose.disabled = true;
    undo.hidden = true;
    const { reader, anchor, source } = current();
    const name = reader.book_id + '.position';
    get('position-name').textContent = name;
    get('position-current').textContent = describe(reader, anchor);
    const bytes = reader.export_position(anchor);
    if (!bytes) return fail(invalid);
    const key = 'sinopia:progress:' + reader.book_id;
    let saved;
    try {
      saved = localStorage.getItem(key);
    } catch {
      return fail('Browser storage is unavailable. No position was changed.');
    }
    if (saved !== null && saved !== new TextDecoder().decode(bytes)) return fail(stale);
    snapshot = { chapter: reader.chapter, anchor, source, name, key, saved, bytes };
    choose.disabled = false;
    undo.hidden = !previous;
  }

  // A resize before selection is harmless. Once a candidate has been laid
  // out, it must still match the host's reader at confirmation.
  function active(task) {
    if (job !== task || !dialog.open) return false;
    const now = current();
    if (now?.source !== snapshot.source || now.anchor !== snapshot.anchor || now.reader.chapter !== snapshot.chapter) {
      return fail(stale);
    }
    if (task.host && task.host !== now.reader) {
      return fail('The layout changed. Choose the file again to review the new layout.');
    }
    return true;
  }

  function step(task) {
    if (!active(task)) return;
    const { reader, byte } = task;
    try {
      const found = seekPassage(reader, byte);
      if (found === undefined) {
        task.timer = setTimeout(() => step(task), 0);
        return;
      }
      if (!found) return fail(invalid);
      const passage = reader.position_excerpt(byte);
      if (passage === undefined) return fail(invalid);
      get('position-heading').textContent = task.undo ? 'Previous position' : 'Imported position';
      get('position-target').textContent = describe(reader, byte);
      get('position-excerpt').textContent = passage.trim() || 'End of page';
      preview.hidden = false;
      status.textContent = '';
      confirm.disabled = false;
    } catch {
      fail('Could not read this passage in the open EPUB.');
    }
  }

  async function review(selected) {
    discard();
    const task = job = { undo: !selected };
    if (!active(task)) return;
    status.textContent = 'Finding the passage…';
    const { source, name } = snapshot;
    if (selected && selected.name !== name) return fail('The filename must match ' + name + '.');
    // Longest canonical v2 record has 10 chapter digits and 20 offset digits.
    if (selected && (!selected.size || selected.size > 33)) return fail(invalid);
    try {
      const bytes = selected ? new Uint8Array(await selected.arrayBuffer()) : previous;
      if (!active(task)) return;
      const target = source.position_file(name, bytes);
      if (!target) return fail(invalid);
      const [chapter, byte] = target;
      if (chapter === snapshot.chapter && byte === snapshot.anchor) {
        return fail('You are already at this position.');
      }
      task.byte = byte;
      task.host = current().reader;
      task.reader = layout(chapter);
      // Opening an empty spine item normally advances to a readable chapter.
      // An imported anchor must belong to the requested item itself.
      if (task.reader.chapter !== chapter) return fail(invalid);
      step(task);
    } catch {
      if (active(task)) fail('Could not read this position or its EPUB chapter.');
    }
  }

  choose.onclick = () => file.click();
  file.onchange = () => {
    const selected = file.files[0];
    file.value = '';
    if (selected && snapshot) review(selected);
  };
  undo.onclick = () => review();
  get('position-cancel').onclick = () => dialog.close();
  confirm.onclick = () => {
    if (confirm.disabled || !job || !active(job)) return;
    const { reader, byte } = job;
    try {
      if (localStorage.getItem(snapshot.key) !== snapshot.saved) return fail(stale);
      reader.save_anchor(byte, localStorage);
    } catch {
      return fail('Could not save this position. Check browser storage and try again.');
    }
    previous = job.undo ? undefined : snapshot.bytes;
    job = undefined; // Ownership passes to the host.
    apply(reader, byte);
    dialog.close();
  };

  return { show, dismiss, forget() { previous = undefined; } };
}
