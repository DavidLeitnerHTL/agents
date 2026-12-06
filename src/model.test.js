process.env.TZ = 'Europe/Vienna';   // clock labels are local time
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { elapsed, quiet, tone, timeLabel, viewModel, shiftTimes } from './model.js';
import { boardHtml, inspectorHtml } from './render.js';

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

test('fallback edge dashed', () => {
  const vm = viewModel(fixture('limit'), NOW);
  const edge = vm.edges.find(e => e.from === 'codexA' && e.to === 'cosA');
  assert.deepEqual(edge, { from: 'codexA', to: 'cosA', live: true, fallback: true });
  assert.equal(vm.edges.find(e => e.from === 'claude' && e.to === 'codexA').live, false);
  assert.equal(vm.nodes.codexA.limit.tone, 'alert');
  assert.equal(vm.nodes.codexA.status, 'Limited until 19:22');
});

test('worker node carries job, model and effort', () => {
  const { codexB, codexA, cosA } = viewModel(fixture('busy'), NOW).nodes;
  assert.equal(codexB.job.title, 'House windows v5 v6 b');
  assert.deepEqual(codexB.chips, ['GPT-6.2 Sol', 'high']);
  assert.equal(codexA.status, 'Crashed 15:31');
  assert.equal(codexA.statusTone, 'alert');
  assert.equal(cosA.value, 'round 3/8');
});

test('cos round without a known total', () => {
  const s = fixture('busy');
  s.agents.cosA.job.of = null;
  assert.equal(viewModel(s, NOW).nodes.cosA.value, 'round 3');
});

test('the timeline keeps its lanes and range while waiting for the first snapshot', () => {
  const { timeline } = viewModel(null, NOW, 'hour');
  assert.equal(timeline.toMs - timeline.fromMs, 3_600_000);
  assert.deepEqual(timeline.rows.map(row => row.label), ['Claude', 'Codex A', 'Codex B', 'CoS A', 'CoS B']);
  assert.ok(timeline.rows.every(row => row.spans.length === 0));
});

test('timeline spans for the last hour', () => {
  const rows = viewModel(fixture('busy'), NOW, 'hour').timeline.rows;
  assert.deepEqual(rows.map(r => r.label), ['Claude', 'Codex A', 'Codex B', 'CoS A', 'CoS B']);
  const codexA = rows.find(r => r.label === 'Codex A');
  assert.deepEqual(codexA.spans.map(s => [s.fromMs, s.toMs, s.outcome]), [[at('2026-12-05T16:42:00Z'), at('2026-12-05T16:59:00Z'), 'ok']]);
  const codexB = rows.find(r => r.label === 'Codex B');
  assert.equal(codexB.spans.at(-1).toMs, NOW);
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

test('inspector lists the newest 8 runs and counts the rest', () => {
  const s = fixture('busy');
  s.runsToday.cosB = Array.from({ length: 20 }, (_, i) => ({ id: `r${i}`, title: `Job ${i}`, project: 'P',
    startedAt: `2026-12-05T1${Math.floor(i / 6)}:${String((i % 6) * 10).padStart(2, '0')}:00Z`,
    endedAt: `2026-12-05T1${Math.floor(i / 6)}:${String((i % 6) * 10 + 5).padStart(2, '0')}:00Z`, outcome: 'ok' }));
  const html = inspectorHtml(viewModel(s, NOW), 'cosB', null);
  assert.equal((html.match(/class="run"/g) ?? []).length, 8);
  assert.match(html, /Job 19/);
  assert.doesNotMatch(html, /Job 11</);
  assert.match(html, /12 more today/);
});

test('no outline gauge at 0 %', () => {
  const s = fixture('busy');
  const rims = snap => (boardHtml(viewModel(snap, NOW)).match(/class="rim"/g) ?? []).length;
  const before = rims(s);
  s.limits.codexA.fiveHour = 0;
  assert.equal(rims(s), before - 1);
});

test('action error shown', () => {
  const vm = viewModel(fixture('busy'), NOW);
  assert.match(inspectorHtml(vm, 'codexB', 'Already finished'), /Already finished/);
  assert.doesNotMatch(inspectorHtml(vm, 'codexB', null), /class="action-error"/);
});
