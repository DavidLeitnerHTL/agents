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

test('unassigned CoS projects are grouped and sorted after named projects', () => {
  assert.deepEqual(rankUsage([
    { project: 'CoS chats (no project)', estimate: true, total: 80 },
    { project: '', estimate: true, total: 20 },
    { project: '', estimate: false, total: 5 },
    { project: 'Agents', estimate: true, total: 15 },
  ], 'project'), [
    { label: 'Agents', estimate: true, total: 15 },
    { label: 'Unknown', estimate: false, total: 5 },
    { label: 'CoS chats (no project)', estimate: true, total: 100 },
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
    lastScan: `${date}T12:00:00Z`, range: 'today', from: date, to: date, recordedAllTime: 0,
    providers: [], accounts: [], models: [], projects: [], days: [],
    coverage: [
      { source: 'codex', account: '', first: date, last: date },
      { source: 'codex', account: 'B', first: date, last: date },
    ],
  });
  assert.match(html, /<li><span>Codex<\/span>/);
  assert.match(html, /<li><span>Codex · Slot B<\/span>/);
});

test('the hero uses the same range totals as the chart with a separate recorded lifetime total', () => {
  const date = '2026-10-21';
  const recorded = { provider: 'codex', source: 'codex', total: 40 };
  const estimate = { provider: 'cos', source: 'cosTool', estimate: true, total: 70 };
  for (const [range, label] of [['today', 'Today'], ['7d', 'Last 7 days'], ['30d', 'Last 30 days'], ['all', 'All time']]) {
    const html = usageHtml({
      lastScan: `${date}T12:00:00Z`, range, from: date, to: date,
      recordedAllTime: 8940000000, recordedSince: '2026-09-22',
      providers: [recorded, estimate], days: [{ ...recorded, day: date }, { ...estimate, day: date }],
      accounts: [], models: [], projects: [], coverage: [],
    });
    for (const key of ['range', 'chart']) {
      assert.match(html, new RegExp(`data-metric="${key}:recorded" data-value="40"`));
      assert.match(html, new RegExp(`data-metric="${key}:estimate" data-value="70"`));
    }
    assert.equal(html.split(`<p>${label}</p>`).length - 1, 2);
    if (range === 'all') assert.match(html, /<p class="usage-all-time">Since Sep 22<\/p>/);
    else assert.match(html, /All time <span[^>]*>8\.94 B<\/span> since Sep 22/);
  }
});

test('the Claude row explains restored days and why Claude Code /usage shows more', () => {
  const date = '2026-12-08';
  const base = {
    lastScan: `${date}T12:00:00Z`, range: 'all', from: date, to: date, recordedAllTime: 1,
    providers: [{ provider: 'claude', source: 'claude', total: 7_900_000_000, cacheRead: 7_900_000_000 }],
    accounts: [], models: [], projects: [], days: [], coverage: [],
  };
  const html = usageHtml({ ...base, claudeHistory: { claudeCodeTotal: 17_100_000_000, restored: 1_600_000_000 } });
  assert.match(html, /Includes <span[^>]*>1\.6 B<\/span> restored for deleted transcripts/);
  assert.match(html, /Claude Code \/usage shows <span[^>]*>17\.1 B<\/span>/);
  assert.doesNotMatch(usageHtml({ ...base, claudeHistory: { claudeCodeTotal: 0, restored: 0 } }), /usage-note/);
});
