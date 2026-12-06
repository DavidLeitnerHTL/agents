import { COLORS, esc, originalTitleHtml } from './render.js';
import { enterView, loadingLines, replaceContent, replaceMarkup } from './motion.js';
import { resolveTitle } from './titles.js';

const providerName = { claude: 'Claude', codex: 'Codex', cos: 'CoS' };
const date = new Intl.DateTimeFormat('en', { dateStyle: 'medium' });
const basename = path => path?.split(/[\\/]/).filter(Boolean).at(-1) ?? '';
const displayDate = at => at > 0 && !Number.isNaN(new Date(at).valueOf()) ? date.format(at) : '';
const titleOf = row => resolveTitle(row, providerName[row.provider] ? `${providerName[row.provider]} session` : 'Orchestra run');

function provider(row) {
  const name = providerName[row.provider];
  return name ? `<span class="project-provider" style="--project-provider:${COLORS[row.provider]}">${esc([name, row.account].filter(Boolean).join(' '))}</span>` : '';
}

function action(label, attrs, primary = false) {
  return `<button type="button" class="btn${primary ? ' project-action' : ''}" ${attrs}>${label}</button>`;
}

function sessionAction(session, title, message = '', messageKey = '') {
  const attrs = `data-id="${esc(session.key)}" data-message="${esc(message)}" data-message-key="${esc(encodeURIComponent(messageKey))}" data-title="${esc(title.text)}"`;
  const read = action('Read', `data-open="read" ${attrs}`, !session.canContinue);
  if (!session.canContinue) return read;
  return (message === '' ? '' : read) + action('Continue', `data-open="continue" ${attrs}`, true);
}

export function projectRows(rows) {
  return rows.map(row => {
    const text = row.session ?? row;
    const title = titleOf(text);
    const attrs = `data-id="${esc(row.id)}" data-title="${esc(title.text)}"`;
    const kind = row.kind === 'unavailable' ? row.status : row.kind;
    let open = '';
    if (row.session) open = sessionAction(row.session, title);
    else if (row.kind === 'handoff') open = action('Read', `data-open="handoff" ${attrs}`, true);
    else if (row.live) open = action('View live', `data-open="live" data-node="${esc(row.live)}" ${attrs}`, true);
    else if (row.review) open = action('Review', `data-open="review" data-id="${esc(row.review)}" data-title="${esc(title.text)}"`, true);
    const status = row.kind === 'run' ? row.status : row.kind === 'unavailable' ? 'Unavailable' : '';
    const meta = [status, displayDate(text.at)].filter(Boolean).join(' · ');
    const pin = action(row.pinned ? 'Unpin' : 'Pin', `data-pin="${esc(kind)}" ${attrs}
      aria-pressed="${Boolean(row.pinned)}" aria-label="Pin ${esc(title.text)}"`);
    return `<li class="project-row" data-motion-row="${esc(row.id)}">
      <div class="project-row-text">
        <strong title="${esc(title.original)}">${esc(title.text)}</strong>
        <div class="project-meta">${provider(text)}${esc(meta)}</div>
        ${originalTitleHtml(title)}
      </div>
      <div class="project-actions">${open}${pin}</div>
    </li>`;
  }).join('');
}

export function searchRows(hits) {
  return hits.map(({ session, snippet, id, messageKey, role, at }) => {
    const title = titleOf(session);
    return `<li class="project-row project-hit" data-motion-row="${esc(id)}">
    <div class="project-row-text">
      <strong title="${esc(title.original)}">${esc(title.text)}</strong>
      <div class="project-meta">${provider(session)}<span title="${esc(session.folder)}">${esc([
        basename(session.folder), role === 'assistant' ? 'Answer' : 'Prompt', displayDate(at || session.at),
      ].filter(Boolean).join(' · '))}</span></div>
      <p title="${esc(snippet)}">${esc(snippet)}</p>
    </div>
    <div class="project-actions">${sessionAction(session, title, id, messageKey)}</div>
  </li>`;
  }).join('');
}

// Index notifications and polling can arrive while a database query is still running.
// Keep one request active and only the latest pending refresh.
export function coalesceLatest(run) {
  let running = false, queued;
  return async (...args) => {
    queued = args;
    if (running) return;
    running = true;
    try {
      while (queued) {
        const next = queued;
        queued = undefined;
        await run(...next);
      }
    } finally {
      running = false;
    }
  };
}

export function connectProjects(invoke, { live, review }) {
  const $ = id => document.getElementById(id);
  const panel = $('projects'), selector = $('project-folder'), input = $('project-query');
  const note = $('project-status'), searchNote = $('project-search-status');
  const actionStatus = () => $(searching ? 'project-search-action-status' : 'project-action-status');
  const matches = $('project-matches'), reader = $('project-reader');
  let visible = false, searching = false, reading = false, folder = null, status;
  let deskRequest = 0, searchRequest = 0, readRequest = 0, timer, scroll = 0, opener, lastQuery;
  const pending = new Set();
  const rendered = new WeakMap();
  const sections = [
    ['pinned', 'project-pinned'], ['recent', 'project-recent'],
    ['active', 'project-active'], ['handoffs', 'project-handoffs'],
  ];

  function showStatus() {
    const text = !invoke ? 'Open Agents to read local history.' : status?.error
      || (status?.building || !status?.ready ? 'Indexing local history…' : '');
    const activeNote = searching ? searchNote : note;
    if (activeNote.textContent !== text) activeNote.textContent = text;
    if (status?.error && !status.ready) $('project-loading').hidden = true;
  }

  function replaceRows(list, html) {
    if (rendered.get(list) === html) return;
    const focused = list.contains(document.activeElement) ? document.activeElement.dataset : null;
    replaceContent(list, html);
    rendered.set(list, html);
    for (const button of list.querySelectorAll('button')) {
      button.disabled = pending.has(button.dataset.id);
      if (focused && focused.id === button.dataset.id && focused.pin === button.dataset.pin
        && focused.open === button.dataset.open && focused.message === button.dataset.message
        && focused.messageKey === button.dataset.messageKey) {
        button.focus({ preventScroll: true });
      }
    }
  }

  const loadDesk = coalesceLatest(async () => {
    if (!visible || searching || reading || !status?.ready) return;
    const ticket = ++deskRequest;
    const requestedFolder = folder;
    try {
      const desk = await invoke('project_desk', { folder: requestedFolder });
      if (ticket !== deskRequest || requestedFolder !== folder || !visible || searching || reading) return;
      const selected = desk.selected;
      if (folder !== null || selected) folder = selected;
      const folders = desk.folders.some(row => row.path === selected) || !selected ? desk.folders
        : [{ path: selected, name: basename(selected) }, ...desk.folders];
      const counts = new Map();
      for (const row of folders) counts.set(row.name, (counts.get(row.name) ?? 0) + 1);
      const options = folders.map(row => `<option value="${esc(row.path)}">${esc(
        counts.get(row.name) > 1 ? row.path : row.name,
      )}</option>`).join('') + '<option value="">No folder</option>';
      if (selector.dataset.options !== options) {
        selector.innerHTML = options;
        selector.dataset.options = options;
      }
      selector.disabled = false;
      selector.value = selected;
      $('project-path').textContent = selected;
      $('project-path').title = selected;
      $('project-path').hidden = !selected;
      for (const [kind, id] of sections) {
        const rows = kind === 'active' ? desk.active.filter(row => !row.pinned) : desk[kind];
        replaceRows($(id), projectRows(rows));
        if (kind === 'pinned') $(id).parentElement.hidden = rows.length === 0;
        else $(`${id}-empty`).hidden = rows.length !== 0 || (kind === 'recent' && status.building);
      }
      $('project-loading').hidden = true;
      showStatus();
    } catch (error) {
      if (ticket === deskRequest && requestedFolder === folder && visible && !searching && !reading) {
        note.textContent = String(error);
        $('project-loading').hidden = true;
      }
    }
  });

  function chooseFolder(next) {
    if (folder === next) return;
    folder = next;
    actionStatus().replaceChildren();
    $('project-path').textContent = next;
    $('project-path').title = next;
    $('project-path').hidden = !next;
    for (const [kind, id] of sections) {
      replaceRows($(id), '');
      if (kind === 'pinned') $(id).parentElement.hidden = true;
      else $(`${id}-empty`).hidden = true;
    }
    note.textContent = 'Loading project…';
    $('project-loading').hidden = false;
    loadDesk();
  }

  const runSearch = coalesceLatest(async (ticket, query) => {
    if (ticket !== searchRequest || !visible || !searching || reading || !status?.ready) return;
    matches.setAttribute('aria-busy', 'true');
    try {
      const hits = await invoke('project_search', { query });
      if (ticket !== searchRequest) return;
      replaceRows(matches, searchRows(hits));
      showStatus();
      if (!hits.length && !status.building) searchNote.textContent = 'No matching messages.';
    } catch (error) {
      if (ticket === searchRequest) {
        replaceRows(matches, '');
        searchNote.textContent = String(error);
      }
    } finally {
      if (ticket === searchRequest) matches.removeAttribute('aria-busy');
    }
  });

  function queueSearch(delay = 95) {
    clearTimeout(timer);
    if (!visible || !searching || reading) return;
    const query = input.value.trim();
    showStatus();
    const changed = query !== lastQuery;
    if (changed) {
      searchRequest++;
      lastQuery = query;
      replaceRows(matches, '');
    }
    if (!invoke || !status?.ready || (query.match(/[\p{L}\p{N}]/gu)?.length ?? 0) < 2) {
      searchRequest++;
      if (!changed) replaceRows(matches, '');
      matches.removeAttribute('aria-busy');
      return;
    }
    matches.setAttribute('aria-busy', 'true');
    const ticket = searchRequest;
    timer = setTimeout(() => runSearch(ticket, query), delay);
  }

  function contents() {
    if (!searching || reading) {
      clearTimeout(timer);
      matches.removeAttribute('aria-busy');
    }
    $('project-desk').hidden = searching || reading;
    $('project-search').hidden = !searching || reading;
    reader.hidden = !reading;
  }

  function tab(search, focus = false) {
    actionStatus().replaceChildren();
    searching = search;
    reading = false;
    readRequest++;
    deskRequest++;
    searchRequest++;
    contents();
    for (const button of $('project-tabs').querySelectorAll('button'))
      button.setAttribute('aria-pressed', String((button.dataset.projectTab === 'search') === search));
    panel.scrollTop = 0;
    showStatus();
    if (searching) {
      queueSearch(0);
      if (focus) input.focus({ preventScroll: true });
    } else loadDesk();
  }

  function refresh(next) {
    if (next) status = next;
    if (!visible || reading) return;
    showStatus();
    if (searching) queueSearch();
    else loadDesk();
  }

  async function read(button, handoff = false) {
    const { id, title, message, messageKey } = button.dataset;
    const original = button.closest('.project-row')?.querySelector('strong')?.title;
    if (!reading) {
      opener = button;
      scroll = panel.scrollTop;
    }
    reading = true;
    searchRequest++;
    deskRequest++;
    const ticket = ++readRequest;
    actionStatus().replaceChildren();
    contents();
    panel.scrollTop = 0;
    $('project-reader-title').textContent = title;
    $('project-reader-title').title = original ?? '';
    $('project-reader-status').textContent = 'Reading…';
    const body = $('project-reader-body');
    const originalHtml = originalTitleHtml({ text: title, original });
    body.innerHTML = originalHtml + loadingLines(5);
    $('project-back').focus({ preventScroll: true });
    try {
      const result = await invoke(handoff ? 'project_handoff' : 'project_passages',
        handoff ? { id } : {
          id, message: message ? Number(message) : null,
          messageKey: messageKey ? decodeURIComponent(messageKey) : null,
          query: message ? lastQuery : null,
        });
      if (ticket !== readRequest || !visible) return;
      replaceMarkup(body, handoff ? `<pre>${esc(result)}</pre>` : originalHtml + result.map(row => `<section class="project-passage">
        <h2>${row.role === 'assistant' ? 'Answer' : 'Prompt'}${row.preview === 'excerpt' ? ' · Matching excerpt' : row.preview === 'truncated' ? ' · Truncated preview' : ''}</h2><pre>${esc(row.text)}</pre>
      </section>`).join(''));
      $('project-reader-status').textContent = !handoff && !result.length
        ? message ? 'This matching message is no longer available. Return to search to refresh.' : 'No indexed messages in this session.'
        : '';
      const match = handoff ? -1 : result.findIndex(row => row.id === Number(message));
      if (match >= 0) body.querySelectorAll('.project-passage')[match]?.scrollIntoView({ block: 'center' });
    } catch (error) {
      if (ticket === readRequest) {
        $('project-reader-status').textContent = String(error);
        replaceMarkup(body, originalHtml);
      }
    }
  }

  async function runAction(button) {
    const { id, open, pin, node, title } = button.dataset;
    if (open === 'read' || open === 'handoff') return read(button, open === 'handoff');
    if (open === 'live') return live(node, id);
    if (open === 'review') return review(id, title, folder, button.closest('.project-row')?.querySelector('strong')?.title);
    if (!invoke || pending.has(id)) return;
    const currentFolder = folder;
    const currentSearch = searching;
    const error = actionStatus();
    error.replaceChildren();
    pending.add(id);
    button.disabled = true;
    try {
      if (open === 'continue') await invoke('project_open', { id });
      else await invoke('project_pin', {
        folder: folder ?? '', kind: pin, id, title, pin: button.getAttribute('aria-pressed') !== 'true',
      });
    } catch (failure) {
      if (visible && !reading && currentSearch === searching && currentFolder === folder) {
        error.textContent = String(failure);
        if (open === 'continue' && !searching) {
          const fallback = document.createElement('button');
          fallback.type = 'button';
          fallback.className = 'btn';
          Object.assign(fallback.dataset, button.dataset, { open: 'read' });
          fallback.textContent = 'Read here';
          error.append(' ', fallback);
        }
      }
    } finally {
      pending.delete(id);
      for (const item of panel.querySelectorAll('button[data-id]')) {
        if (item.dataset.id === id) item.disabled = false;
      }
      if (pin) loadDesk();
    }
  }

  $('project-tabs').addEventListener('click', event => {
    const button = event.target.closest('[data-project-tab]');
    if (!button) return;
    const search = button.dataset.projectTab === 'search';
    const animate = search !== searching || reading;
    tab(search, true);
    if (animate) enterView($(search ? 'project-search' : 'project-desk'), event.detail > 0);
  });
  input.addEventListener('input', event => { if (!event.isComposing) queueSearch(); });
  input.addEventListener('compositionend', () => queueSearch());
  selector.addEventListener('change', () => {
    chooseFolder(selector.value);
  });
  $('project-browse').addEventListener('click', async () => {
    if (!invoke) return;
    try {
      const selected = await invoke('task_browse', { folder });
      if (selected) chooseFolder(selected);
    } catch (error) {
      note.textContent = String(error);
    }
  });
  $('project-back').addEventListener('click', () => {
    reading = false;
    readRequest++;
    contents();
    panel.scrollTop = scroll;
    opener?.focus({ preventScroll: true });
    refresh();
  });
  panel.addEventListener('click', event => {
    const button = event.target.closest('button[data-open], button[data-pin]');
    if (button) runAction(button);
  });
  setInterval(loadDesk, 5000);
  return {
    async show(active) {
      visible = active;
      if (!active) {
        clearTimeout(timer);
        matches.removeAttribute('aria-busy');
        searchRequest++;
        deskRequest++;
        readRequest++;
        if (reading) {
          reading = false;
          contents();
        }
        return;
      }
      showStatus();
      if (!status && invoke) {
        $('project-loading').hidden = false;
        try {
          const current = await invoke('project_status');
          if (!status) status = current;
        } catch (error) {
          if (visible) {
            note.textContent = String(error);
            $('project-loading').hidden = true;
          }
          return;
        }
      }
      refresh();
    },
    refresh,
  };
}
