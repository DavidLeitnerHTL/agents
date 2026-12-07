import assert from 'node:assert/strict';
import test from 'node:test';
import { connectRuns, receiptHtml, reviewHtml, routingHtml } from './runs-view.js';

const receipt = {
  id: 'log:1', title: '<title>', project: 'Example', folder: null, provider: 'chat',
  account: 'B', model: 'example-model', exit: 124, switchedFrom: ['A'], fallbackFrom: 'codex',
  endedAt: '2026-01-02T10:00:00Z', durationSec: 75,
};

test('receipts show the recorded route and fall back to the project name', () => {
  const html = receiptHtml(receipt);
  assert.match(html, /&lt;title&gt;/);
  assert.match(html, /Timed out/);
  assert.match(html, /class="run-folder">Example<\/p>/);
  assert.match(html, /CoS · Profile B · example-model/);
  assert.match(html, /1 min 15 s/);
  assert.match(html, /Fallback from Codex/);
  assert.doesNotMatch(html, /<title>/);
});

test('receipt outcomes show a reason with the existing tones', () => {
  for (const [exit, provider, label, tone] of [
    [0, 'codex', 'Completed', 'run-ok'],
    [124, 'codex', 'Timed out', 'tone-wait'],
    [130, 'codex', 'Interrupted', 'tone-wait'],
    [3, 'chat', 'CoS unavailable', 'tone-alert'],
    [3, 'codex', 'No worker was free', 'tone-alert'],
    [27, 'chat', 'Failed (exit 27)', 'tone-alert'],
  ]) {
    assert.match(receiptHtml({ ...receipt, exit, provider }), new RegExp(`class="${tone}"[^>]*>${label.replace(/[()]/g, '\\$&')}</span>`));
  }
});

test('receipt project paths appear only in the row tooltip', () => {
  for (const path of ['C:/Projects/A&B/', 'C:\\Projects\\A&B\\']) {
    const html = receiptHtml({ ...receipt, folder: path });
    const escaped = path.replace('&', '&amp;');
    assert.ok(html.includes(`title="${escaped}"`));
    assert.equal(html.split(escaped).length, 2);
    assert.match(html, /class="run-folder">A&amp;B<\/p>/);
  }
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

function mockRunsDocument(t) {
  const nodes = new Map();
  function element() {
    return {
      listeners: {}, attributes: {}, dataset: {},
      addEventListener(name, fn) { this.listeners[name] = fn; },
      setAttribute(name, value) { this.attributes[name] = value; },
      replaceChildren() {}, focus() {}, querySelectorAll() { return []; }, getClientRects() { return []; },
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
  return { $: globalThis.document.getElementById, tabs };
}

test('opening a receipt from Projects selects the Receipts tab even after Routing', async t => {
  const { $, tabs } = mockRunsDocument(t);
  const runs = connectRuns(async () => ({ summary: 'Example summary', diff: null }));
  tabs[1].listeners.click();
  assert.equal(tabs[1].attributes['aria-pressed'], 'true');
  assert.equal($('run-outcome-filter').hidden, true);
  await runs.open('done:example', { id: 'done:example', title: 'Example', folder: 'X:/example' });
  assert.equal(tabs[0].attributes['aria-pressed'], 'true');
  assert.equal(tabs[1].attributes['aria-pressed'], 'false');
  assert.equal($('run-review').hidden, false);
  assert.equal($('run-outcome-filter').hidden, false);
});

test('receipts restore and save the filter and expand repeats newest first', async t => {
  const { $ } = mockRunsDocument(t);
  const saved = new Map([['agents.runs.outcome', 'failed']]);
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: { getItem: key => saved.get(key), setItem: (key, value) => saved.set(key, value) },
  });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous);
    else delete globalThis.localStorage;
  });
  const queries = [];
  const runs = connectRuns(async (_command, args) => {
    queries.push(args);
    return { groups: [[receipt, { ...receipt, id: 'older', endedAt: '2026-01-02T09:00:00Z' }]], days: [], projects: [] };
  });
  $('run-project').value = $('run-day').value = '';
  assert.equal($('run-outcome').value, 'failed');
  runs.show(true);
  await Promise.resolve();
  assert.equal(queries.at(-1).outcome, 'failed');
  const list = $('run-receipts');
  assert.match(list.innerHTML, /aria-expanded="false"[^>]+>×2/);
  assert.doesNotMatch(list.innerHTML, /data-review="older"/);
  $('run-list').listeners.click({
    target: { closest: selector => selector === '[data-repeat]' ? { dataset: { repeat: 'older' } } : null },
  });
  assert.match(list.innerHTML, /aria-expanded="true"[^>]+>×2/);
  assert.match(list.innerHTML, /data-review="log:1"[\s\S]*data-review="older"/);
  $('run-outcome').value = 'completed';
  $('run-outcome').listeners.change();
  await Promise.resolve();
  assert.equal(queries.at(-1).outcome, 'completed');
  assert.equal(saved.get('agents.runs.outcome'), 'completed');
});
