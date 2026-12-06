import { test } from 'node:test';
import assert from 'node:assert/strict';
import { projectRows, searchRows } from './projects-view.js';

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
  const html = searchRows([{ session, id: 8, role: 'assistant', snippet: 'Indexed answer' }]);
  assert.match(html, /data-open="read"[^>]+data-message="8"/);
  assert.match(html, /data-open="continue"[^>]+data-id="cos:B:1"/);
});

test('a pinned run keeps its pin identity and opens the saved receipt', () => {
  const html = projectRows([{ kind: 'run', id: 'codex-1-1234', title: 'Build', pinned: true,
    status: 'Finished', review: 'done:codex-1-1234' }]);
  assert.match(html, /data-open="review"[^>]+data-id="done:codex-1-1234"/);
  assert.match(html, /data-pin="run"[^>]+data-id="codex-1-1234"/);
});
