import assert from 'node:assert/strict';
import test from 'node:test';
import { COS_DOWN, groupNeeds, needOccurrence, nextNeedsExpiry, parseDismissals, visibleNeeds } from './activity.js';

const now = Date.parse('2026-12-06T09:00:00Z');
const hour = 3600000;
const row = (id, age, active = false, reason = 'Chat error') => ({
  id, at: new Date(now - age).toISOString(), active, reason,
});

test('only active needs or events from the past twelve hours survive, including the boundary', () => {
  const rows = [
    row('old failure', 12 * hour + 1), row('recent failure', 2 * hour),
    row('old wait', 48 * hour, true, 'Waiting for tool approval'),
    row('boundary', 12 * hour), row('future', -1),
    { id: 'invalid', at: 'invalid', active: false },
    row('old error', 48 * hour, true),
  ];
  assert.deepEqual(visibleNeeds(rows, new Map(), now).map(r => r.id),
    ['recent failure', 'old wait', 'boundary', 'old error']);
  assert.equal(visibleNeeds(rows, new Map(), now + 1).some(r => r.id === 'boundary'), false);
  assert.equal(nextNeedsExpiry(visibleNeeds(rows, new Map(), now)), now + 1);
  assert.equal(nextNeedsExpiry([rows[2]]), Infinity);
  assert.equal(rows.length, 7);
});

test('dismissal survives serialized storage, but a new occurrence in the same session appears', () => {
  const old = row('cos:A/chat', 20 * hour, true);
  const dismissed = new Map([[old.id, needOccurrence(old)]]);
  const restored = parseDismissals(JSON.stringify([...dismissed]));
  assert.deepEqual(visibleNeeds([old], restored, now), []);
  const next = row(old.id, hour, true);
  assert.deepEqual(visibleNeeds([next], restored, now), [next]);
  const changedReason = { ...old, reason: 'Waiting for tool approval' };
  assert.deepEqual(visibleNeeds([changedReason], restored, now), [changedReason]);
});

test('malformed storage cannot hide needs, and inactive waiting labels alone do not keep stale rows', () => {
  const old = row('old wait', 30 * hour, false, 'Waiting for tool approval');
  const recent = row('__proto__', 1);
  for (const raw of [null, '{}', 'bad json', '[null,["__proto__",123]]']) {
    assert.deepEqual(visibleNeeds([old, recent], parseDismissals(raw), now), [recent]);
  }
});

test('a finalized receipt can correct its time and reason without undoing dismissal', () => {
  const first = { ...row('run:one', hour), occurrence: 'run:one' };
  const dismissed = new Map([[first.id, needOccurrence(first)]]);
  const finalized = { ...first, at: new Date(now - hour + 1000).toISOString(), reason: 'Worker timed out' };
  assert.deepEqual(visibleNeeds([finalized], dismissed, now), []);
  const next = { ...finalized, id: 'run:two', occurrence: 'run:two' };
  assert.deepEqual(visibleNeeds([next], dismissed, now), [next]);
});

test('runs stopped only by an unavailable CoS collapse into one row where the first one was', () => {
  const row = (id, reason, project) => ({ id, at: `2026-12-07T12:0${id}:00Z`, reason, project, title: `task ${id}` });
  const rows = [row(9, 'Waiting for input'), row(8, COS_DOWN, 'desk'), row(7, 'Worker failed', 'lamp'),
    row(6, COS_DOWN, 'rug'), row(5, COS_DOWN, 'desk')];
  const grouped = groupNeeds(rows);
  assert.deepEqual(grouped.map(r => r.id), [9, 'group:cos-unavailable', 7]);
  assert.equal(grouped[1].title, '3 CoS runs stopped');
  assert.equal(grouped[1].project, 'desk, rug');
  assert.equal(grouped[1].at, rows[1].at);
  assert.deepEqual(grouped[1].members.map(r => r.id), [8, 6, 5]);
  assert.deepEqual(groupNeeds(rows.slice(0, 3)).map(r => r.id), [9, 8, 7]);
});
