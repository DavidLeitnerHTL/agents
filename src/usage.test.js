import { test } from 'node:test';
import assert from 'node:assert/strict';
import { compactTokens, dailySeries, rankUsage, splitUsage } from './usage.js';
import { usageHtml } from './usage-view.js';

test('formats short token counts without rounding across a unit boundary', () => {
  for (const [number, label] of [[0, '0'], [999, '999'], [12400, '12.4 k'], [386000000, '386 M'],
    [1240000000, '1.24 B'], [999999, '1 M'], [1000000000000, '1 T']]) {
    assert.equal(compactTokens(number), label);
  }
});

test('keeps estimates separate when ranking the same model or project', () => {
  const rows = [
    { model: 'gpt', source: 'codex', total: 14 },
    { model: 'gpt', source: 'cosTool', total: 30, estimate: true },
    { model: 'gpt', source: 'cosVisible', total: 3, estimate: true },
    { model: 'gpt', source: 'codex', total: 5 },
  ];
  assert.deepEqual(rankUsage(rows, 'model'), [
    { label: 'gpt', total: 33, estimate: true },
    { label: 'gpt', total: 19, estimate: false },
  ]);
});

test('fills missing local dates and gives recorded and estimated usage separate daily series', () => {
  const days = dailySeries([
    { day: '2026-03-28', source: 'claude', total: 15 },
    { day: '2026-03-28', source: 'codex', total: 7 },
    { day: '2026-03-30', source: 'cosVisible', total: 3 },
  ], '2026-03-28', '2026-03-30');
  assert.deepEqual(days, [
    { day: '2026-03-28', claude: 15, codex: 7, estimate: 0 },
    { day: '2026-03-29', claude: 0, codex: 0, estimate: 0 },
    { day: '2026-03-30', claude: 0, codex: 0, estimate: 3 },
  ]);
});

test('token bar uses disjoint buckets and leaves empty kinds out', () => {
  assert.deepEqual(splitUsage({ input: 20, cacheRead: 70, output: 5, reasoning: 5, total: 100 }),
    [['Input', 20], ['Cache read', 70], ['Output', 5], ['Reasoning', 5]]);
});

test('coverage displays the default Codex home without a slot label', () => {
  const date = '2026-03-30';
  const html = usageHtml({
    lastScan: `${date}T12:00:00Z`, from: date, to: date, recordedAllTime: 0, estimateAllTime: 0,
    providers: [], accounts: [], models: [], projects: [], days: [],
    coverage: [
      { source: 'codex', account: '', first: date, last: date },
      { source: 'codex', account: 'B', first: date, last: date },
    ],
  });
  assert.match(html, /<li><span>Codex<\/span>/);
  assert.match(html, /<li><span>Codex · Slot B<\/span>/);
});
