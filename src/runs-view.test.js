import assert from 'node:assert/strict';
import test from 'node:test';
import { receiptHtml, reviewHtml, routingHtml } from './runs-view.js';

test('receipts show the recorded route and missing folder honestly', () => {
  const html = receiptHtml({
    id: 'log:1', title: '<title>', project: 'Example', folder: null, provider: 'chat',
    account: 'B', model: 'example-model', exit: 124, switchedFrom: ['A'], fallbackFrom: 'codex',
    endedAt: '2026-01-02T10:00:00Z', durationSec: 75,
  });
  assert.match(html, /&lt;title&gt;/);
  assert.match(html, /Timed out/);
  assert.match(html, /CoS · Profile B · example-model/);
  assert.match(html, /1 min 15 s/);
  assert.match(html, /Fallback from Codex/);
  assert.doesNotMatch(html, /<title>/);
});

test('review opens with collapsed patches and escapes local text', () => {
  const html = reviewHtml({
    summary: '<script>example</script>', diff: { truncated: false, files: [
      { name: 'notes<1>.txt', kind: 'Unstaged', patch: '+<img>' },
    ] },
  });
  assert.match(html, /&lt;script&gt;example/);
  assert.match(html, /<details[ >]/);
  assert.doesNotMatch(html, /<details[^>]*\bopen\b/);
  assert.match(html, /notes&lt;1&gt;\.txt/);
  assert.doesNotMatch(html, /<img>/);
});

test('routing gives a denominator and preserves unknown durations', () => {
  const html = routingHtml({ runs: 4, switches: 1, fallbacks: 1, groups: [
    { provider: 'codex', account: null, completed: 0, medianSec: null },
    { provider: 'chat', account: 'B', completed: 2, medianSec: 12 },
  ] });
  assert.match(html, /1 of 4 runs · 25%/);
  assert.match(html, /No timed completions/);
  assert.match(html, /12 s/);
});
