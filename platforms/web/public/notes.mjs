import { seekPassage } from './position.mjs';

// The native dialog keeps long notes scrollable and traps focus. Its only
// input from a publication is text, never markup, attributes or URLs.
export function createNotes({ get, current, layout, paragraphGap, apply }) {
  const dialog = get('tools');
  const title = get('tool-title');
  const body = get('note-text');
  const links = get('note-links');
  const back = get('note-back');
  const go = get('note-go');
  const status = get('note-status');
  let panel, host, job;

  function dismiss() {
    clearTimeout(job?.timer);
    job?.reader.free();
    panel?.free();
    job = panel = host = undefined;
    title.removeAttribute('tabindex');
    body.textContent = status.textContent = '';
    links.replaceChildren();
  }

  function paint() {
    title.textContent = panel.truncated ? panel.title + ' · Excerpt' : panel.title;
    title.tabIndex = -1;
    const parts = panel.text ? panel.text.split(/\n{2,}|\u2029/u) : [];
    body.replaceChildren(...parts.map(text => {
      const span = document.createElement('span');
      span.textContent = text;
      return span;
    }));
    body.style.setProperty('--note-gap', paragraphGap() + 'px');
    body.style.setProperty('--note-size', Math.max(16, Number(get('size').value) - 2) + 'px');
    links.replaceChildren();
    panel.items.forEach((label, index) => {
      const button = document.createElement('button');
      button.dir = 'auto';
      button.textContent = label;
      button.onclick = () => {
        if (!job && panel.choose(host.reader, index)) paint();
      };
      links.append(button);
    });
    go.hidden = !panel.target;
    back.hidden = false;
    status.textContent = !body.textContent && !links.childElementCount && go.hidden
      ? 'No notes or links on this page.' : '';
    dialog.scrollTop = 0;
    title.focus({ preventScroll: true });
  }

  function fail(message) {
    dismiss();
    go.hidden = back.hidden = true;
    status.textContent = message;
  }

  // A destination may be far into a chapter. Seek on a spare layout in
  // bounded steps, keeping the current page and history until it succeeds.
  function jump(target, forward) {
    if (!target || job || !host) return;
    const [chapter, byte] = target;
    if (host.anchor === byte && host.reader.chapter === chapter && forward === undefined) {
      status.textContent = 'You are already here.';
      return;
    }
    go.hidden = back.hidden = true;
    body.textContent = '';
    links.replaceChildren();
    status.textContent = 'Finding the passage…';
    const invalid = 'This link is unavailable.';
    function step(task) {
      if (!dialog.open || job !== task) return;
      if (current()?.reader !== host.reader || document.hidden) return fail('Reopen the link to try again.');
      try {
        const found = seekPassage(task.reader, byte);
        if (found === undefined) {
          task.timer = setTimeout(() => step(task), 0);
          return;
        }
        if (!found || !host.source.commit_jump(host.reader, host.anchor, task.reader, byte, forward)) {
          return fail(invalid);
        }
      } catch {
        return fail(invalid);
      }
      job = undefined;
      apply(task.reader, byte);
      dialog.close();
    }
    try {
      job = { reader: layout(chapter) };
      if (job.reader.chapter !== chapter) return fail(invalid);
    } catch {
      return fail(invalid);
    }
    step(job);
  }

  function show(request) {
    host = current();
    if (typeof request === 'boolean') return jump(host.source.history_target(request), request);
    panel = request ?? host.reader.notes();
    paint();
  }

  back.onclick = () => {
    if (panel.back(host.reader)) paint();
    else dialog.close();
  };
  go.onclick = () => jump(panel.target);
  return { show, dismiss };
}
