// The host owns the dialog and all reader transitions. Only the Add button
// hands file contents to storage. The shelf itself uses metadata throughout.
export function createLibrary({ root, store, openFile, notify }) {
  const doc = root.ownerDocument;
  const dialog = root.closest('dialog');
  let book, books, opening;
  let generation = 0;
  let writes = Promise.resolve();

  function element(tag, className, text) {
    const node = doc.createElement(tag);
    node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function button(className, text, action) {
    const node = element('button', className, text);
    node.type = 'button';
    node.onclick = action;
    return node;
  }

  root.classList.add('web-library');
  const now = element('div', 'library-now');
  const title = element('bdi', 'library-title');
  const add = button('library-add', 'Add current book', () => change());
  add.disabled = true;
  now.append(title, add);
  const hint = element('p', 'library-hint');
  const status = element('p', 'library-status');
  status.setAttribute('role', 'status');
  status.tabIndex = -1;
  const retry = button('library-retry', 'Retry loading library', show);
  retry.hidden = true;
  const list = element('ol', 'library-list');
  list.setAttribute('role', 'list');
  list.setAttribute('aria-label', 'Saved books, most recent first');
  root.append(now, hint, status, retry, list);

  function updateCurrent() {
    const saved = books?.some(item => item.id === book?.id);
    title.textContent = book?.title || book?.name || 'No book open';
    add.disabled = !books || saved || !book?.file;
    add.textContent = saved ? 'In library' : 'Add current book';
    hint.textContent = !book?.file && !saved
      ? 'Open a local EPUB or text file to add it here.'
      : 'Added books are stored in this browser for offline reading. Removing a copy keeps your progress.';
  }

  // Serialize metadata touches with explicit writes. A new view waits for
  // committed changes, but never waits for an older view's list or file read.
  function write(action) {
    const result = writes.then(action);
    writes = result.catch(() => {});
    return result;
  }

  function active(token) {
    return token === generation && dialog.open;
  }

  function current(next) {
    book = next;
    const reopening = opening?.id === next.id && active(opening.token);
    if (next.file) {
      write(async () => {
        if (book !== next) return;
        if (reopening || (await store.list()).some(item => item.id === next.id)) {
          if (book === next) await store.touch(next.id);
        }
      }).catch(() => {
        if (book === next) notify('Could not update recently opened books.');
      });
    }
    // openFile reports the new book before resolving. Let its caller close
    // this view, but invalidate an outstanding read on an unrelated open.
    if (dialog.open && !reopening) return show();
    return writes;
  }

  function busy(message) {
    root.setAttribute('aria-busy', 'true');
    status.textContent = message;
    retry.hidden = true;
    add.disabled = true;
    for (const node of list.querySelectorAll('button')) node.disabled = true;
  }

  function ready(message) {
    root.setAttribute('aria-busy', 'false');
    updateCurrent();
    for (const node of list.querySelectorAll('button')) node.disabled = false;
    status.textContent = message;
  }

  function failure(message) {
    ready(message);
    notify(message);
  }

  function focus(node) {
    // Disabling a focused button can move focus to the document. Don't
    // interrupt someone who has since tabbed to the host's close button.
    if (doc.activeElement === doc.body || root.contains(doc.activeElement)) node?.focus();
  }

  function row(item, index) {
    const li = element('li', 'library-row');
    const name = item.title || item.name;
    const label = name === item.name ? name : `${name} (${item.name})`;
    const open = button('library-open', '', () => reopen(item, open));
    open.setAttribute('aria-label', 'Open ' + label);
    if (item.id === book?.id) open.setAttribute('aria-current', 'true');
    const size = item.size >= 1_000_000
      ? (item.size / 1_000_000).toFixed(1) + ' MB'
      : Math.ceil(item.size / 1000) + ' KB';
    open.append(element('bdi', 'library-title', name),
      element('bdi', 'library-detail', name === item.name ? size : item.name + ' · ' + size));
    const remove = button('library-remove', 'Remove', () => change(item, index));
    remove.setAttribute('aria-label', 'Remove ' + label + ' from library');
    li.append(open, remove);
    return li;
  }

  async function load(token, message = '', index) {
    try {
      await writes;
      if (!active(token)) return;
      const items = await store.list();
      if (!active(token)) return;
      books = items;
      list.replaceChildren(...books.map(row));
      const empty = books.length ? '' : 'No saved books yet.';
      ready([message, empty].filter(Boolean).join(' '));
      if (index !== undefined) {
        const rows = list.querySelectorAll('.library-open');
        focus(rows[Math.min(index, rows.length - 1)] || (add.disabled ? status : add));
      }
    } catch {
      if (!active(token)) return;
      books = undefined;
      list.replaceChildren();
      retry.hidden = false;
      failure('Could not load saved books. Check browser storage access and try again.');
    }
  }

  function show() {
    books = undefined;
    updateCurrent();
    list.replaceChildren();
    busy('Loading saved books…');
    return load(++generation);
  }

  async function change(item, index = 0) {
    const target = item || book;
    const token = ++generation;
    busy(item ? 'Removing book…' : 'Saving book…');
    try {
      await write(() => item ? store.remove(item.id) : store.save(target));
    } catch {
      const message = item ? 'Could not remove this book. Try again.'
        : 'Could not add this book. Check available browser storage and try again.';
      if (!active(token)) return notify(message);
      failure(message);
      focus(item ? list.querySelectorAll('.library-remove')[index] : add);
      return;
    }
    if (active(token)) await load(token, item ? 'Book removed.' : 'Book added.', index);
  }

  async function reopen(item, trigger) {
    const token = ++generation;
    busy('Opening book…');
    try {
      const file = await store.file(item.id);
      if (!active(token)) return;
      if (!file) {
        const message = 'This copy is no longer available. Open the original file to add it again.';
        notify(message);
        return load(token, message, 0);
      }
      opening = { id: item.id, token };
      const opened = await openFile(file);
      if (!active(token)) return;
      if (opened) {
        dialog.close();
        return;
      }
    } catch {
      // A rejected file read and a rejected host open both leave the
      // previous book available and the dialog open for another choice.
    } finally {
      if (opening?.token === token) opening = undefined;
    }
    if (active(token)) {
      failure('Could not open this saved book. Try opening the original file.');
      focus(trigger);
    }
  }

  // Tab and Enter/Space retain their native button behavior. Vertical
  // movement stays in the same column, including on Remove.
  root.onkeydown = event => {
    // Let Page Up/Down scroll the dialog without turning the page behind it.
    if (!['PageUp', 'PageDown', 'Home', 'End', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown']
      .includes(event.key)) return;
    event.stopPropagation();
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (!list.contains(event.target)) return;
    const buttons = [...list.querySelectorAll('button')];
    const at = buttons.indexOf(event.target);
    if (at < 0) return;
    const next = {
      ArrowUp: at - 2, ArrowDown: at + 2, ArrowLeft: at - at % 2, ArrowRight: at - at % 2 + 1,
      Home: at % 2, End: buttons.length - 2 + at % 2,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    buttons[next]?.focus();
  };
  return { current, show };
}
