import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { viewModel } from './model.js';
import { accountsHtml, boardHtml, inspectorHtml, timelineHtml } from './render.js';

const now = Date.parse('2026-12-05T17:30:00Z');
const fixture = name => JSON.parse(readFileSync(new URL(`./fixtures/${name}.json`, import.meta.url), 'utf8'));
const workers = count => Array.from({ length: count }, (_, i) => ({
  id: `worker-${i}`, kind: i < 7 ? 'codex' : 'cos', account: i < 7 ? 'A' : 'B',
  title: 'Same chat title', project: 'Sample project', model: 'Sample model', effort: 'high',
  startedAt: new Date(now - (count - i) * 60_000).toISOString(),
}));

test('active chats occupy provider groups and retain distinct keys even on the same account', () => {
  for (const count of [0, 1, 5, 12]) {
    const active = workers(count);
    const vm = viewModel(fixture('quiet'), now, 'hour', { active });
    const cards = vm.groups.flatMap(group => group.chats);
    assert.equal(vm.header.running, count);
    assert.equal(cards.length, count);
    assert.equal(new Set(cards.map(card => card.key)).size, count);
    assert.deepEqual(vm.groups.map(group => [group.kind, group.chats.length]), [
      ['codex', Math.min(7, count)], ['cos', Math.max(0, count - 7)],
    ].filter(([, length]) => length > 0));
    const html = boardHtml(vm);
    assert.equal((html.match(/data-motion-row="worker:/g) ?? []).length, count);
    for (const card of cards) {
      const inspector = inspectorHtml(vm, card.key);
      assert.match(inspector, new RegExp(`data-action="stop" data-id="${card.job.id}"`));
      if (card.kind === 'cos') assert.match(inspector, new RegExp(`data-follow-up="${card.job.id}"`));
    }
    assert.equal((html.match(/<button type="button" class="node worker/g) ?? []).length, count);
    assert.match(html, /data-node="supervisor"/);
    assert.doesNotMatch(html, /data-node="(?:codex|cos)[AB]"/);
  }
});

test('live Orchestra workers stay visible when V-Notch is missing or stale', () => {
  const [job] = workers(1);
  for (const snapshot of [null, fixture('busy')]) {
    const vm = viewModel(snapshot, now + 46_000, 'hour', { active: [job] });
    assert.equal(vm.stale, true);
    assert.equal(vm.header.running, 1);
    assert.equal(vm.header.waiting, 0);
    assert.deepEqual(vm.groups.flatMap(group => group.chats.map(chat => chat.job.id)), [job.id]);
    assert.match(boardHtml(vm), /Same chat title/);
  }
});

test('the same log entry keeps one lane after Orchestra adds a worker ID', () => {
  const snapshot = fixture('quiet');
  const [job] = workers(1);
  const endedAt = new Date(now - 1000).toISOString();
  const published = { ...job, id: 'log-201', title: 'Review [email hidden]', endedAt, outcome: 'ok' };
  const receipt = { ...published, id: job.id, logId: `log:201:${endedAt}`,
    startedAt: new Date(now - 90_000).toISOString() };
  snapshot.runsToday = { codexA: [published] };
  const vm = viewModel(snapshot, now, 'hour', { active: [job], completed: [receipt] });
  assert.deepEqual(vm.timeline.rows.slice(1).map(row => row.key), [`worker:${job.id}`]);
  assert.equal(vm.groups.length, 0);
});

test('expired snapshot limits yield to the reported current window', () => {
  const snapshot = fixture('quiet');
  const resetsAt = new Date(now - 1000).toISOString();
  snapshot.limits = { codexA: { fiveHour: 100, resetsAt } };
  snapshot.agents.codexA = { state: 'limited', limitedUntil: resetsAt };
  const vm = viewModel(snapshot, now, 'hour', { accounts: {
    codexA: { kind: 'codex', account: 'A', fiveHour: 0 },
  } });
  const account = vm.accounts.find(account => account.key === 'codexA');
  assert.equal(account.limit.pct, 0);
  assert.equal(account.limited, false);
  assert.equal(account.limitedUntil, null);
});

test('snapshot supplies the existing card metadata and one entry per matching worker', () => {
  const snap = fixture('busy');
  const job = snap.agents.codexB.job;
  const active = [{ ...job, kind: 'codex', account: 'B', model: 'raw-model', lastToolAt: null }];
  const vm = viewModel(snap, now, 'hour', { active });
  assert.equal(vm.header.running, 3);
  assert.deepEqual(vm.nodes[`worker:${job.id}`].chips, [job.model, job.effort]);
  assert.equal(vm.nodes[`worker:${job.id}`].job.lastToolAt, job.lastToolAt);
  assert.match(boardHtml(vm), /round 3\/8/);
  assert.equal(viewModel(fixture('many'), now).nodes.claude.sessions.length, 5);
  const limited = accountsHtml(viewModel(fixture('limit'), now));
  assert.match(limited, /Codex A/);
  assert.match(limited, /Limited until/);
});

test('timeline sorts chats by start time, clips the range, and keeps Claude in the default eight lanes', () => {
  const active = workers(12);
  const vm = viewModel({ ...fixture('quiet'), runsToday: {} }, now, 'hour', { active });
  assert.deepEqual(vm.timeline.rows.slice(1).map(row => row.label), active.map(row => row.title));
  assert.deepEqual(vm.timeline.rows.slice(1).map(row => row.key), active.slice().reverse().map(row => `worker:${row.id}`));
  assert.equal(vm.timeline.rows[0].kind, 'claude');
  assert.equal(vm.timeline.rows[1].account.name, 'CoS B');
  assert.equal((timelineHtml(vm).match(/class="row"/g) ?? []).length, 8);
  assert.match(timelineHtml(vm), /\+5 more/);
  assert.equal((timelineHtml(vm, true).match(/class="row"/g) ?? []).length, 13);
  assert.match(timelineHtml(vm, true), /Show fewer/);
  assert.ok(viewModel(fixture('busy'), now, 'today').timeline.rows.length > viewModel(fixture('busy'), now).timeline.rows.length);
});

test('a completed worker keeps its lane and supersedes a matching active record', () => {
  const [job] = workers(1);
  const completion = { ...job, endedAt: new Date(now - 1000).toISOString(), outcome: 'failed' };
  const vm = viewModel(fixture('quiet'), now, 'hour', { active: [job], completed: [completion] });
  assert.equal(vm.groups.length, 0);
  assert.equal(vm.timeline.rows[1].key, `worker:${job.id}`);
  assert.deepEqual(vm.timeline.rows[1].spans, [{ fromMs: Date.parse(job.startedAt), toMs: now - 1000, outcome: 'failed' }]);
});

test('snapshot and Orchestra completion copies share a lane without merging distinct chats', () => {
  const snapshot = fixture('busy');
  const { id, ...shelf } = snapshot.runsToday.codexA[1];
  snapshot.runsToday.codexA[1].id = 'log-212';
  const completed = [
    { ...shelf, id, kind: 'codex', account: 'A' },
    { ...shelf, id: 'another-chat', kind: 'codex', account: 'A',
      startedAt: '2026-12-05T16:53:00Z', endedAt: '2026-12-05T17:20:00Z' },
  ];
  const vm = viewModel(snapshot, now, 'hour', { completed });
  assert.deepEqual(vm.timeline.rows.filter(row => row.label === shelf.title).map(row => row.key),
    ['worker:another-chat', `worker:${id}`]);
});

test('one finished receipt cannot replace two distinct log runs with similar metadata', () => {
  const active = workers(1);
  const [job] = active;
  const completed = [{ ...job, endedAt: new Date(now - 1000).toISOString(), outcome: 'ok' }];
  const snapshot = fixture('quiet');
  snapshot.runsToday = { codexA: [
    { ...completed[0], id: 'log-201' },
    { ...completed[0], id: 'log-302', endedAt: new Date(now - 2000).toISOString() },
  ] };
  const vm = viewModel(snapshot, now, 'hour', { active, completed });
  assert.equal(vm.timeline.rows.length, 3);
  assert.equal(vm.groups.length, 0);
});

test('the strip shows reported limits for extra slots and a known CoS reset time', () => {
  const snapshot = fixture('quiet');
  const limitedUntil = '2026-12-05T19:00:00Z';
  const vm = viewModel(snapshot, now, 'hour', { accounts: {
    codexC: { kind: 'codex', account: 'C', fiveHour: 61, limitedUntil },
    cosB: { kind: 'cos', account: 'B', limitedUntil },
  } });
  const codex = vm.accounts.find(account => account.key === 'codexC');
  assert.equal(codex.limit.pct, 61);
  assert.equal(codex.limitedUntil, limitedUntil);
  assert.equal(vm.accounts.find(account => account.key === 'cosB').limitedUntil, limitedUntil);
  assert.match(accountsHtml(vm), /Codex C.*61%.*Limited until/);
});
