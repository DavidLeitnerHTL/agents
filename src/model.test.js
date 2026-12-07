process.env.TZ = 'Europe/Vienna';   // clock labels are local time
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { elapsed, quiet, tone, timeLabel, todayRuns, viewModel, shiftTimes } from './model.js';
import { accountsHtml, boardHtml, inspectorHtml } from './render.js';

const fixture = name => JSON.parse(fs.readFileSync(new URL(`./fixtures/${name}.json`, import.meta.url), 'utf8'));
const at = iso => Date.parse(iso);
const NOW = at('2026-12-05T17:30:00Z');

test('elapsed formats', () => {
  assert.equal(elapsed('2026-12-05T17:29:15Z', NOW), '45s');
  assert.equal(elapsed('2026-12-05T17:18:00Z', NOW), '12m');
  assert.equal(elapsed('2026-12-05T16:25:00Z', NOW), '1h 05m');
});

test('quiet only when running and ≥180 s', () => {
  assert.equal(quiet('2026-12-05T17:25:48Z', 'run', NOW), 'quiet 4m');
  assert.equal(quiet('2026-12-05T17:27:01Z', 'run', NOW), null);
  assert.equal(quiet('2026-12-05T17:00:00Z', 'wait', NOW), null);
  assert.equal(quiet(null, 'run', NOW), null);
});

test('timeLabel prefers quiet, then waiting, then elapsed', () => {
  assert.deepEqual(timeLabel({ state: 'run', startedAt: '2026-12-05T17:05:00Z', lastToolAt: '2026-12-05T17:25:48Z' }, NOW), { text: 'quiet 4m', tone: 'wait' });
  assert.deepEqual(timeLabel({ state: 'wait', startedAt: '2026-12-05T16:51:00Z' }, NOW), { text: 'waiting for you', tone: 'wait' });
  assert.deepEqual(timeLabel({ state: 'run', startedAt: '2026-12-05T17:05:00Z', lastToolAt: '2026-12-05T17:29:40Z' }, NOW), { text: '25m', tone: 'normal' });
});

test('tone at 90', () => {
  assert.equal(tone(89), 'normal');
  assert.equal(tone(90), 'alert');
});

test('stale after 45 s', () => {
  const s = fixture('busy');
  assert.equal(viewModel(s, NOW + 44_000).stale, false);
  assert.equal(viewModel(s, NOW + 46_000).stale, true);
  assert.equal(viewModel(null, NOW).stale, true);
});

test('header counts', () => {
  assert.deepEqual(viewModel(fixture('busy'), NOW).header, { running: 3, waiting: 1 });
  assert.deepEqual(viewModel(fixture('quiet'), NOW).header, { running: 0, waiting: 0 });
});

test('a malformed findings count cannot enter board or inspector markup', () => {
  const snap = fixture('busy');
  snap.supervisor.findingsToday = '" <mark>Invalid count</mark>';
  const vm = viewModel(snap, NOW);
  assert.equal(vm.nodes.supervisor.findingsToday, 0);
  assert.doesNotMatch(boardHtml(vm), /Invalid count/);
  assert.doesNotMatch(inspectorHtml(vm, 'supervisor'), /Invalid count/);
});

test('claude node lists 5', () => {
  const vm = viewModel(fixture('many'), NOW);
  assert.equal(vm.nodes.claude.sessions.length, 5);
  assert.deepEqual(vm.header, { running: 5, waiting: 2 });
});

test('a limited account stays on the strip while the remaining chats have cards', () => {
  const vm = viewModel(fixture('limit'), NOW);
  assert.equal(vm.accounts.find(account => account.key === 'codexA').limit.tone, 'alert');
  assert.match(accountsHtml(vm), /Limited until 19:22/);
  assert.doesNotMatch(boardHtml(vm), /data-node="codexA"/);
});

test('worker node carries job, model and effort', () => {
  const { 'worker:codex-b3': codex } = viewModel(fixture('busy'), NOW).nodes;
  assert.equal(codex.job.title, 'House windows v5 v6 b');
  assert.deepEqual(codex.chips, ['GPT-6.2 Sol', 'high']);
});

test('cos round without a known total', () => {
  const s = fixture('busy');
  s.agents.cosA.job.of = null;
  const board = boardHtml(viewModel(s, NOW));
  assert.match(board, /round 3</);
  assert.doesNotMatch(board, /round 3\//);
});

test('the timeline keeps its lanes and range while waiting for the first snapshot', () => {
  const { timeline } = viewModel(null, NOW, 'hour');
  assert.equal(timeline.toMs - timeline.fromMs, 3_600_000);
  assert.deepEqual(timeline.rows.map(row => row.label), ['Claude']);
  assert.ok(timeline.rows.every(row => row.spans.length === 0));
});

test('timeline spans for the last hour', () => {
  const rows = viewModel(fixture('busy'), NOW, 'hour').timeline.rows;
  assert.deepEqual(rows.map(r => r.label), ['Claude', 'Review lamp model', 'House windows v5 v6 b', 'Shelf export', 'Garage 2003 data']);
  const shelf = rows.find(r => r.label === 'Shelf export');
  assert.deepEqual(shelf.spans, [{ fromMs: at('2026-12-05T16:42:00Z'), toMs: at('2026-12-05T16:59:00Z'), outcome: 'ok' }]);
  assert.equal(rows[2].spans[0].toMs, NOW);
});

test('claude row merges overlapping sessions', () => {
  const claude = viewModel(fixture('busy'), NOW, 'hour').timeline.rows[0];
  assert.deepEqual(claude.spans.map(s => [s.fromMs, s.toMs]), [
    [at('2026-12-05T16:31:00Z'), at('2026-12-05T16:40:00Z')], [at('2026-12-05T16:45:00Z'), at('2026-12-05T17:05:00Z')], [at('2026-12-05T17:18:00Z'), NOW]]);
});

test('shiftTimes moves a fixture to now', () => {
  const shifted = shiftTimes(fixture('busy'), NOW + 60_000);
  assert.equal(shifted.updatedAt, '2026-12-05T17:31:00.000Z');
  assert.equal(shifted.claude[0].startedAt, '2026-12-05T17:19:00.000Z');
});

test('no outline gauge at 0 %', () => {
  const s = fixture('busy');
  const rims = snap => (boardHtml(viewModel(snap, NOW)).match(/class="rim"/g) ?? []).length;
  const before = rims(s);
  s.limits.claude.fiveHour = 0;
  assert.equal(rims(s), before - 1);
});

test('action error shown', () => {
  const vm = viewModel(fixture('busy'), NOW);
  assert.match(inspectorHtml(vm, 'worker:codex-b3', 'Already finished'), /Already finished/);
  assert.doesNotMatch(inspectorHtml(vm, 'worker:codex-b3', null), /class="action-error"/);
});

test('the live strip leads with Claude and shows each week next to the 5-hour window', () => {
  const snapshot = { updatedAt: new Date(NOW).toISOString(), limits: {
    claude: { fiveHour: 31, week: 14, resetsAt: '2026-12-05T19:00:00Z' },
    codexA: { fiveHour: 4, week: 92, resetsAt: '2026-12-05T20:00:00Z' },
  } };
  const vm = viewModel(snapshot, NOW);
  assert.equal(vm.accounts[0].key, 'claude');
  assert.deepEqual(vm.accounts[0].limit, { pct: 31, tone: 'normal', week: 14, weekTone: 'normal', resetsAt: '20:00' });
  const html = accountsHtml(vm);
  assert.match(html, /account-chip claude[\s\S]*31%[\s\S]*W 14%/);
  assert.match(html, /chip-week num tone-alert" title="5-hour window 4 %, resets 21:00 · week 92 %">W 92%/);
});

test('today counts runs since local midnight and lists the newest three', () => {
  const run = (id, endedAt, outcome = 'ok') => ({ id, title: `run ${id}`, endedAt, outcome });
  const t = todayRuns([run(1, '2026-12-04T22:59:00Z'), run(2, '2026-12-04T23:01:00Z', 'failed'),
    run(3, '2026-12-05T10:00:00Z'), run(4, '2026-12-05T12:00:00Z', 'crashed'), run(5, '2026-12-05T16:00:00Z'),
    run(6, '2026-12-05T18:00:00Z')], NOW);
  assert.equal(t.total, 4);
  assert.equal(t.failed, 2);
  assert.deepEqual(t.recent.map(r => r.id), [5, 4, 3]);
  const html = boardHtml({ ...viewModel(fixture('quiet'), NOW), today: t });
  assert.match(html, /data-node="today"[\s\S]*<b class="num">4<\/b><span>runs · <span class="tone-alert">2 failed/);
  assert.doesNotMatch(html, /data-node="today"[^>]*role=/);
});
