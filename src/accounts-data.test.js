import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { readiness, codexRow, readRecentCodexUsage, claudeBudget } from '../src-tauri/src/accounts.mjs';

const now = new Date('2026-01-01T10:00:00Z');
const window = (used, resetsAt = '2026-01-01T11:00:00Z') => ({ used, resetsAt });

test('only observed current windows establish readiness; expired reports remain unknown', () => {
  assert.equal(readiness({ fiveHour: window(20), week: window(30) }, now), 'Ready');
  assert.equal(readiness({ fiveHour: window(100), week: window(30) }, now), 'At limit');
  assert.equal(readiness({ fiveHour: window(100, '2026-01-01T09:00:00Z'), week: window(30) }, now), 'Unknown');
  assert.equal(readiness(null, now), 'Unknown');
});

test('codex metadata excludes paths and credential material, with no fabricated fresh usage', () => {
  const slot = { name: 'A', home: 'private', email: 'test@example.invalid', token: 'secret' };
  const row = codexRow(slot, { loggedIn: true, usage: { fresh: true }, blocked: null, shared: false }, now);
  assert.equal(row.status, 'Unknown');
  assert.equal(row.fiveHour, null);
  assert.ok(!JSON.stringify(row).includes('secret'));
  assert.ok(!JSON.stringify(row).includes('private'));
  assert.equal(codexRow(slot, { loggedIn: false, blocked: null, shared: false }, now).status, 'Sign in required');
  assert.equal(codexRow(slot, { loggedIn: true, blocked: '2026-01-01T12:00:00Z', shared: false }, now).status, 'At limit');
});

test('a saved Codex row keeps its report and reset times without probe credentials', () => {
  const usage = { asOf: now.toISOString(), fiveHour: window(20), week: window(40), token: 'private-probe-token' };
  const row = codexRow({ name: 'A' }, { loggedIn: true, usage, live: true }, now);
  const snapshot = JSON.stringify({ checkedAt: now.toISOString(), accounts: [row] });
  const [restored] = JSON.parse(snapshot).accounts;
  assert.equal(restored.status, 'Ready');
  assert.equal(restored.asOf, usage.asOf);
  assert.deepEqual(restored.fiveHour, usage.fiveHour);
  assert.deepEqual(restored.week, usage.week);
  assert.doesNotMatch(snapshot, /private-probe-token/);
});

test('a failed live probe is unknown, while a confirmed weekly-only plan is usable', () => {
  const slot = { name: 'A', email: 'old@example.invalid' };
  assert.equal(codexRow(slot, { loggedIn: null, usage: { week: window(10) }, shared: false }, now).status, 'Unknown');
  const row = codexRow(slot, { loggedIn: true, usage: { week: window(10) }, live: true, shared: false, email: 'new@example.invalid' }, now);
  assert.equal(row.status, 'Ready');
  assert.equal(row.email, 'new@example.invalid');
});

test('historical Codex fallback reads a bounded tail, skips malformed lines and uses the newest report', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'agents-account-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, 'rollout-test.jsonl');
  const event = used => JSON.stringify({ timestamp: now.toISOString(), payload: { rate_limits: {
    primary: { used_percent: used, resets_at: +now / 1000 + 3600 },
    secondary: { used_percent: 30, resets_at: +now / 1000 + 86400 },
  } } }) + '\n';
  fs.writeFileSync(file, event(99) + 'x'.repeat(1024 * 1024) + '\n' + event(10) + event(20) + '{"partial"');
  assert.equal(readRecentCodexUsage(dir, 1024).fiveHour.used, 20);
  fs.appendFileSync(file, 'x'.repeat(2048));
  assert.equal(readRecentCodexUsage(dir, 1024), null);
});

test('historical reports are ordered by event time, not file modification time', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'agents-account-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const event = (used, timestamp) => JSON.stringify({ timestamp, payload: { rate_limits: {
    secondary: { used_percent: used, resets_at: +now / 1000 + 86400 },
  } } }) + '\n';
  const recent = path.join(dir, 'rollout-recent.jsonl');
  const touched = path.join(dir, 'rollout-touched.jsonl');
  fs.writeFileSync(recent, event(20, now.toISOString()));
  fs.writeFileSync(touched, event(90, new Date(+now - 60000).toISOString()));
  fs.utimesSync(recent, now, now);
  fs.utimesSync(touched, new Date(+now + 60000), new Date(+now + 60000));
  assert.equal(readRecentCodexUsage(dir).week.used, 20);
});

test('a bounded tail retains a complete first record and rejects a cut record', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'agents-account-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, 'rollout-boundary.jsonl');
  const line = JSON.stringify({ timestamp: now.toISOString(), payload: {
    text: 'Unicode: ä',
    rate_limits: { secondary: { used_percent: 42, resets_at: +now / 1000 + 3600 } }
  } }) + '\r\n';
  fs.writeFileSync(file, 'previous record\n' + line);
  const size = Buffer.byteLength(line);
  assert.equal(readRecentCodexUsage(dir, size).week.used, 42);
  assert.equal(readRecentCodexUsage(dir, size - 1), null);
});

test('Claude refresh respects recent Orchestra attempts and writes only the Agents quota cache', async t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'agents-account-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const source = path.join(dir, 'orchestra');
  const cache = path.join(dir, 'agents', 'claude-usage.json');
  fs.mkdirSync(source);
  const original = JSON.stringify({ updatedAt: '2026-01-01T09:00:00Z', stale: true, claude: { week: window(10) } });
  fs.writeFileSync(path.join(source, 'budget.json'), original);
  fs.writeFileSync(path.join(source, 'claude-attempt.json'), JSON.stringify({ attemptedAt: now.toISOString() }));
  let calls = 0;
  const fetchUsage = async () => { calls++; return { fiveHour: window(20), week: window(30), token: 'not persisted' }; };
  assert.equal((await claudeBudget(source, cache, now, fetchUsage)).stale, true);
  assert.equal(calls, 0);
  const later = new Date(+now + 61000);
  assert.equal((await claudeBudget(source, cache, later, fetchUsage)).claude.week.used, 30);
  assert.equal(calls, 1);
  assert.equal((await claudeBudget(source, cache, later, fetchUsage)).claude.week.used, 30);
  assert.equal(calls, 1);
  assert.equal(fs.readFileSync(path.join(source, 'budget.json'), 'utf8'), original);
  assert.deepEqual(fs.readdirSync(source).sort(), ['budget.json', 'claude-attempt.json']);
  assert.doesNotMatch(fs.readFileSync(cache, 'utf8'), /not persisted/);
});

test('a report predating changed Claude credentials cannot establish readiness', async t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'agents-account-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const cache = path.join(dir, 'agents', 'claude-usage.json');
  const previous = new Date(+now - 30000).toISOString();
  fs.writeFileSync(path.join(dir, 'budget.json'), JSON.stringify({
    updatedAt: previous, claude: { asOf: previous, fiveHour: window(10), week: window(20) }
  }));
  let calls = 0;
  const result = await claudeBudget(dir, cache, now, async () => { calls++; return null; }, +now - 10000);
  assert.equal(result, null);
  assert.equal(calls, 0);
});
