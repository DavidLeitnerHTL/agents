import assert from 'node:assert/strict';
import test from 'node:test';
import { connectRuns, receiptHtml, reviewHtml, routingHtml } from './runs-view.js';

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

test('opening a receipt from Projects selects the Receipts tab even after Routing', async t => {
  const nodes = new Map();
  function element() {
    return {
      listeners: {}, attributes: {}, dataset: {},
      addEventListener(name, fn) { this.listeners[name] = fn; },
      setAttribute(name, value) { this.attributes[name] = value; },
      replaceChildren() {}, focus() {}, querySelectorAll() { return []; },
    };
  }
  const tabs = ['receipts', 'routing'].map(runs => Object.assign(element(), { dataset: { runs } }));
  nodes.set('runs-tabs', { querySelectorAll: () => tabs });
  const previous = globalThis.document;
  globalThis.document = {
    getElementById(id) {
      if (!nodes.has(id)) nodes.set(id, element());
      return nodes.get(id);
    },
  };
  t.after(() => {
    if (previous === undefined) delete globalThis.document;
    else globalThis.document = previous;
  });
  const runs = connectRuns(async () => ({ summary: 'Example summary', diff: null }));
  tabs[1].listeners.click();
  assert.equal(tabs[1].attributes['aria-pressed'], 'true');
  await runs.open('done:example', { id: 'done:example', title: 'Example', folder: 'X:/example' });
  assert.equal(tabs[0].attributes['aria-pressed'], 'true');
  assert.equal(tabs[1].attributes['aria-pressed'], 'false');
  assert.equal(nodes.get('run-review').hidden, false);
});
