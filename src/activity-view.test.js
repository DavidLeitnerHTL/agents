import assert from 'node:assert/strict';
import test from 'node:test';
import { connectionsHtml, historyDaysHtml, historyHtml, needsHtml } from './activity-view.js';

test('Needs You shows a calm empty state and escapes local display text', () => {
  assert.match(needsHtml([]), /Nothing needs you/);
  const html = needsHtml([{
    id: 'claude-1', title: '<script>example</script>', project: 'Example',
    source: 'Claude', reason: 'Waiting for input or permission',
    at: '2026-01-02T09:10:00Z', action: 'focus',
  }]);
  assert.match(html, /&lt;script&gt;/);
  assert.doesNotMatch(html, /<script>/);
  assert.equal((html.match(/<button/g) ?? []).length, 2);
  assert.match(html, /data-dismiss="claude-1"/);
  assert.match(html, /aria-label="Dismiss &lt;script&gt;example&lt;\/script&gt;"/);
});

test('History shows newest days first and labels fallbacks', () => {
  const options = historyDaysHtml(['2026-01-01', '2026-01-02']);
  const html = historyHtml([{
    title: 'Example run', kind: 'fallback', source: 'CoS A', at: '2026-01-01T10:00:00Z',
  }]);
  assert.ok(options.indexOf('2026-01-02') < options.indexOf('2026-01-01'));
  assert.match(html, /Fallback to CoS/);
  assert.doesNotMatch(html, /data-dismiss/);
});

test('History distinguishes a failed request from an empty day', () => {
  assert.match(historyHtml(null), /Loading history/);
  assert.match(historyHtml([]), /No alerts recorded/);
  assert.match(historyHtml([], true), /This day could not be loaded/);
});

test('Connection rows include the fix and format a reset that falls on another day', () => {
  const html = connectionsHtml([{ name: 'Codex A', status: 'Exhausted',
    hint: 'Use another slot or wait for the reset.', until: '2026-01-02T09:10:00Z' }]);
  assert.match(html, /Jan 2/);
  assert.match(html, /Use another slot or wait for the reset/);
});
