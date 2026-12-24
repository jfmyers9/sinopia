// Install only on request. Keep the native button focused for status and retry.
export function offlineSetup(button, status) {
  if (!window.isSecureContext || !('serviceWorker' in navigator)) return;
  const script = new URL('offline.js', import.meta.url);
  const scope = new URL('./', script);
  button.hidden = false;
  button.onclick = async () => {
    if (button.getAttribute('aria-disabled') === 'true') return;
    button.setAttribute('aria-disabled', 'true');
    status.textContent = 'Saving the reader and bundled samples…';
    try {
      const workers = navigator.serviceWorker;
      const existing = await workers.getRegistration(scope);
      if ([existing?.active, existing?.waiting, existing?.installing]
        .some(worker => worker && worker.scriptURL !== script.href)) {
        throw new Error('Another application controls this address.');
      }
      const registration = await workers.register(script);
      const worker = registration.installing || registration.waiting || registration.active;
      await new Promise((resolve, reject) => {
        function check() {
          if (worker.state === 'activated' || (worker.state === 'installed' && registration.active)) resolve();
          else if (worker.state === 'redundant') reject();
          else return;
          worker.removeEventListener('statechange', check);
        }
        worker.addEventListener('statechange', check);
        check();
      });
      status.textContent = 'Reader saved. Reopen this site offline and choose a saved book in Library.';
    } catch {
      status.textContent = 'Could not save the reader. Check the connection and browser storage, then retry.';
      button.removeAttribute('aria-disabled');
    }
  };
}

// The host owns the dialog and all reader transitions. Only explicit Add
// and Import actions hand file contents to storage.
export function createLibrary({ root, store, openFile, notify, matches, navigate, shared = [] }) {
  const doc = root.ownerDocument;
  const dialog = root.closest('dialog');
  let book, books, opening, searchTimer;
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
  const resume = button('library-continue', 'Continue reading', () => reopen(continuation(), resume));
  const title = element('bdi', 'library-title');
  resume.append(title);
  const add = button('library-add', 'Add current book', () => change());
  add.disabled = true;
  now.append(resume, add);
  const hint = element('p', 'library-hint');
  const controls = element('div', 'library-controls');
  const search = element('input', 'library-search');
  search.type = 'search';
  search.maxLength = 64;
  search.placeholder = 'Title, author or filename';
  search.setAttribute('aria-label', 'Search saved books');
  controls.append(search);
  function choice(field, caption, options) {
    const label = element('label', 'library-choice', caption);
    const select = element('select', 'library-' + field);
    for (const [value, text] of Object.entries(options)) {
      const option = element('option', '', text);
      option.value = value;
      select.append(option);
    }
    label.append(select);
    controls.append(label);
    return select;
  }
  const filter = choice('filter', 'Filter', {
    all: 'All books', favourite: 'Favourites', finished: 'Finished', unfinished: 'Unfinished',
  });
  const sort = choice('sort', 'Sort by', { recent: 'Recent', title: 'Title', name: 'Filename' });
  const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
  search.oninput = filter.onchange = sort.onchange = () => display();
  const status = element('p', 'library-status');
  status.setAttribute('role', 'status');
  status.tabIndex = -1;
  const retry = button('library-retry', 'Retry loading library', show);
  retry.hidden = true;
  const list = element('ol', 'library-list');
  list.setAttribute('role', 'list');
  list.setAttribute('aria-label', 'Saved books');
  root.prepend(now, hint);
  root.append(controls, status, retry, list);

  // A bundled text preview must not displace the last saved book. Use the
  // catalog's recent order, independent of any search, filter or display sort.
  function continuation() {
    return book?.file ? book : books?.[0];
  }

  function updateCurrent() {
    const target = continuation();
    const saved = books?.some(item => item.id === book?.id);
    now.hidden = !target;
    resume.disabled = !target;
    title.textContent = target?.title || target?.name || '';
    const detail = target && target.name !== title.textContent ? ' (' + target.name + ')' : '';
    resume.setAttribute('aria-label', 'Continue reading ' + title.textContent + detail);
    add.hidden = !book?.file;
    add.disabled = !books || saved || !book?.file;
    add.textContent = saved ? 'In library' : 'Add current book';
    hint.hidden = !books;
    if (book?.file) {
      hint.textContent = saved ? 'Removing a copy keeps your progress and marks.'
        : 'Add a copy in this browser for offline reading.';
    } else {
      hint.textContent = target ? 'Choose a saved book to read offline.'
        : 'Close Library, choose Open file, then Library → Add current book.';
    }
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

  function route(action) {
    return navigate(dialog.open && !root.hidden, Boolean(book), action);
  }

  function current(next) {
    book = next;
    const reopening = opening?.id === next.id && active(opening.token);
    if (next.file) {
      // touch ignores unsaved IDs and never needs to read marks or files.
      write(() => {
        if (book === next) return store.touch(next.id);
      }).catch(() => {
        if (book === next) notify('Could not update recently opened books.');
      });
    }
    // openFile reports the new book before resolving. Let its caller close
    // this view, but invalidate an outstanding read on an unrelated open.
    if (dialog.open && !root.hidden && !reopening) return show();
    return writes;
  }

  function busy(message, loading = false) {
    // A first catalog read can finish behind the shared shelf. A local
    // book open or write must settle before switching views.
    for (const button of shared) button.disabled = !loading;
    root.setAttribute('aria-busy', 'true');
    status.textContent = message;
    retry.hidden = true;
    controls.hidden = !books?.length;
    search.disabled = filter.disabled = sort.disabled = true;
    // Returning to the open book doesn't depend on the catalog read.
    resume.disabled = !loading || !book?.file;
    add.disabled = true;
    for (const node of list.querySelectorAll('button')) node.disabled = true;
  }

  function ready(message) {
    for (const button of shared) button.disabled = false;
    root.setAttribute('aria-busy', 'false');
    updateCurrent();
    controls.hidden = !books?.length;
    search.disabled = filter.disabled = sort.disabled = false;
    for (const node of list.querySelectorAll('button')) node.disabled = false;
    status.textContent = message;
  }

  function failure(message) {
    ready(message);
    if (!root.hidden) notify(message);
  }

  function focus(node) {
    // Disabling a focused button can move focus to the document. Don't
    // interrupt someone who has since tabbed to the host's close button.
    if (doc.activeElement === doc.body || root.contains(doc.activeElement)) node?.focus();
  }

  function row(item, index) {
    const li = element('li', 'library-row');
    const name = [item.title || item.name, item.author].filter(Boolean).join(' — ');
    const label = name === item.name ? name : `${name} (${item.name})`;
    const open = button('library-open', '', () => reopen(item, open));
    open.setAttribute('aria-label', 'Open ' + label);
    if (item.id === book?.id) open.setAttribute('aria-current', 'true');
    const size = item.size >= 1_000_000
      ? (item.size / 1_000_000).toFixed(1) + ' MB'
      : Math.ceil(item.size / 1000) + ' KB';
    open.append(element('bdi', 'library-title', name),
      element('bdi', 'library-detail', name === item.name ? size : item.name + ' · ' + size));
    function mark(field, caption) {
      const toggle = button('library-' + field, caption, () => toggleMark(item, field, toggle, index));
      toggle.setAttribute('aria-label', caption + ' ' + label);
      toggle.setAttribute('aria-pressed', String(Boolean(item[field])));
      return toggle;
    }
    const remove = button('library-remove', 'Remove', () => change(item, index));
    remove.setAttribute('aria-label', 'Remove ' + label + ' from library');
    li.append(open, mark('favourite', 'Favourite'), mark('finished', 'Finished'), remove);
    return li;
  }

  // Search up to five of the 64 metadata entries per task. Changing the
  // query or leaving the dialog cancels the next batch.
  function display(message = '', index, field = 'open') {
    clearTimeout(searchTimer);
    const token = ++generation;
    const query = search.value.slice(0, search.maxLength).trim();
    const results = [];
    const mode = filter.value;
    let cursor = 0;
    list.replaceChildren();
    function step() {
      if (!active(token)) return;
      const end = query ? Math.min(cursor + 5, books.length) : books.length;
      for (; cursor < end; cursor++) {
        const item = books[cursor];
        if (mode === 'unfinished' && item.finished) continue;
        if (mode === 'finished' && !item.finished) continue;
        if (mode === 'favourite' && !item.favourite) continue;
        if (!query || matches(query, item.title, item.author || '', item.name)) results.push(item);
      }
      if (cursor < books.length) {
        status.textContent = 'Searching…';
        searchTimer = setTimeout(step, 0);
        return;
      }
      const key = sort.value;
      if (key !== 'recent') results.sort((a, b) => collator.compare(a[key], b[key]));
      list.replaceChildren(...results.map(row));
      let summary = results.length + (results.length === 1 ? ' book' : ' books');
      if (!results.length) summary = books.length ? 'No matching books.' : 'No saved books yet.';
      status.textContent = [message, summary].filter(Boolean).join(' ');
      if (index !== undefined) {
        const targets = list.querySelectorAll('.library-' + field);
        const fallback = books.length ? search : add.disabled ? status : add;
        focus(targets[Math.min(index, targets.length - 1)] || fallback);
      }
    }
    step();
  }

  async function load(token, message = '', index, field) {
    try {
      await writes;
      if (!active(token)) return;
      const items = await store.list();
      if (!active(token)) return;
      books = items;
      ready('');
      display(message, index, field);
    } catch {
      if (!active(token)) return;
      books = undefined;
      list.replaceChildren();
      retry.hidden = false;
      failure('Could not load saved books. Check browser storage access and try again.');
    }
  }

  async function toggleMark(item, field, trigger, index) {
    const token = ++generation;
    busy('Updating book…');
    try {
      await write(() => store.setMark(item.id, field, !item[field]));
    } catch {
      const message = 'Could not update this book. Check browser storage and try again.';
      if (!active(token)) return notify(message);
      // The live result count doubles as the error message and is replaced
      // on retry. Avoid a second, stale alert below the list.
      ready(message);
      focus(trigger);
      return;
    }
    const message = field === 'favourite'
      ? (item.favourite ? 'Removed from favourites.' : 'Added to favourites.')
      : (item.finished ? 'Marked unfinished.' : 'Marked finished.');
    if (active(token)) await load(token, message, index, field);
  }

  function show({ imported } = {}) {
    books = undefined;
    updateCurrent();
    list.replaceChildren();
    busy('Loading saved books…', true);
    if (imported === undefined) return load(++generation);
    search.value = '';
    filter.value = 'all';
    sort.value = 'recent';
    return load(++generation, imported ? 'Book imported.' : 'Already in library.', imported ? 0 : undefined);
  }

  function dismiss() {
    // The same dialog can immediately be reused for a different tool.
    ++generation;
    clearTimeout(searchTimer);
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
    // A stale search row is not a selection. A startup preview is not the
    // saved book's reading session, even if the EPUB has the same identity.
    const retained = trigger === resume ? item === book : book && book.id === item.id && !book.sample;
    const selection = !item || !root.contains(trigger) || trigger.disabled ? 'unavailable'
      : retained ? 'retained' : 'book';
    const next = route(selection);
    if (next === 'resume') return dialog.close();
    if (next !== 'open') return;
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
      // Also guard the host's asynchronous File.arrayBuffer() read. The same
      // native dialog may have already been closed and opened again.
      const opened = await openFile(file, { id: item.id, active: () => active(token) });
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
    // Focus can still be in the shelf until the queued close event fires.
    if (!dialog.open || root.hidden) return;
    // Let Page Up/Down scroll the dialog without turning the page behind it.
    if (!['PageUp', 'PageDown', 'Home', 'End', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown']
      .includes(event.key)) return;
    event.stopPropagation();
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (!list.contains(event.target)) return;
    const buttons = [...list.querySelectorAll('button')];
    const at = buttons.indexOf(event.target);
    if (at < 0) return;
    const columns = 4;
    const column = at % columns;
    const next = {
      ArrowUp: at - columns, ArrowDown: at + columns,
      ArrowLeft: column ? at - 1 : at, ArrowRight: column + 1 < columns ? at + 1 : at,
      Home: column, End: buttons.length - columns + column,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    buttons[next]?.focus();
  };
  function importBook(entry, signal) {
    return write(() => store.save(entry, { ifAbsent: true, signal }));
  }

  return { current, show, dismiss, importBook, route };
}
