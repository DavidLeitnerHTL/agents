import { test } from 'node:test';
import assert from 'node:assert/strict';
import { coalesceLatest, connectProjects, projectRows, searchRows } from './projects-view.js';

const session = {
  key: 'cos:B:1', provider: 'cos', account: 'B', title: '<script>title', folder: 'X:/example',
  canContinue: true, at: 0,
};

test('a session uses the recorded profile and escapes the title in the project desk', () => {
  const html = projectRows([{ kind: 'session', id: session.key, session, pinned: true }]);
  assert.match(html, /CoS B/);
  assert.match(html, /&lt;script&gt;title/);
  assert.match(html, />Continue</);
  assert.match(html, /aria-pressed="true"/);
  assert.doesNotMatch(html, /<script>/);
});

test('search offers a local reading action for unavailable sessions and escapes snippets', () => {
  const html = searchRows([{ session: { ...session, canContinue: false }, id: 7, role: 'assistant', snippet: 'a <button> test' }]);
  assert.match(html, />Read</);
  assert.match(html, /a &lt;button&gt; test/);
  assert.match(html, /data-message="7"/);
});

test('a search match can be read in place or continued in the original app', () => {
  const html = searchRows([{ session, id: 8, messageKey: 'assistant_message\0example', role: 'assistant', snippet: 'Indexed answer' }]);
  assert.match(html, /data-open="read"[^>]+data-message="8"/);
  assert.match(html, /data-open="continue"[^>]+data-id="cos:B:1"/);
  assert.match(html, /data-message-key="assistant_message%00example"/);
  assert.doesNotMatch(html, /\0/);
});

test('a pinned run keeps its pin identity and opens the saved receipt', () => {
  const html = projectRows([{ kind: 'run', id: 'codex-1-1234', title: 'Build', pinned: true,
    status: 'Finished', review: 'done:codex-1-1234' }]);
  assert.match(html, /data-open="review"[^>]+data-id="done:codex-1-1234"/);
  assert.match(html, /data-pin="run"[^>]+data-id="codex-1-1234"/);
});

test('slow background requests never overlap and retain only the latest queued refresh', async () => {
  const calls = [];
  let release;
  const run = coalesceLatest(async value => {
    calls.push(value);
    if (value === 'first') await new Promise(resolve => { release = resolve; });
  });
  const first = run('first');
  await run('obsolete');
  await run('latest');
  assert.deepEqual(calls, ['first']);
  release();
  await first;
  assert.deepEqual(calls, ['first', 'latest']);
  await run('next');
  assert.deepEqual(calls, ['first', 'latest', 'next']);
});

test('switching project folders removes the previous folder’s actionable rows immediately', async t => {
  const nodes = new Map();
  const element = () => ({
    dataset: {}, listeners: {}, parentElement: {}, value: '', innerHTML: '',
    addEventListener(name, fn) { this.listeners[name] = fn; },
    replaceChildren() { this.innerHTML = ''; },
    querySelectorAll() { return []; }, contains() { return false; },
    getClientRects() { return []; },
    setAttribute() {}, removeAttribute() {},
  });
  const previous = globalThis.document;
  const interval = globalThis.setInterval;
  globalThis.document = {
    getElementById(id) {
      if (!nodes.has(id)) nodes.set(id, element());
      return nodes.get(id);
    },
  };
  t.after(() => {
    if (previous === undefined) delete globalThis.document;
    else globalThis.document = previous;
    globalThis.setInterval = interval;
  });
  globalThis.setInterval = () => 0;
  const first = 'X:/example', second = 'X:/other';
  const desk = selected => ({
    selected, folders: [{ path: first, name: 'Example' }, { path: second, name: 'Other' }],
    pinned: [], active: [], handoffs: [],
    recent: [{ kind: 'session', id: session.key, session }],
  });
  let release;
  const projects = connectProjects(async (command, args) => {
    if (command === 'project_status') return { ready: true, building: false };
    if (args.folder === second) return new Promise(resolve => { release = resolve; });
    return desk(first);
  }, {});
  await projects.show(true);
  await new Promise(setImmediate);
  assert.match(nodes.get('project-recent').innerHTML, /Continue/);
  const selector = nodes.get('project-folder');
  selector.value = second;
  selector.listeners.change();
  assert.equal(nodes.get('project-recent').innerHTML, '');
  release({ ...desk(second), recent: [] });
  await new Promise(setImmediate);
  assert.equal(nodes.get('project-recent').innerHTML, '');
  assert.equal(nodes.get('project-path').textContent, second);
});
