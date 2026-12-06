import test from 'node:test';
import assert from 'node:assert/strict';
import { readiness, codexRow } from '../src-tauri/src/accounts.mjs';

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

test('a failed live probe is unknown, while a confirmed weekly-only plan is usable', () => {
  const slot = { name: 'A', email: 'old@example.invalid' };
  assert.equal(codexRow(slot, { loggedIn: null, usage: { week: window(10) }, shared: false }, now).status, 'Unknown');
  const row = codexRow(slot, { loggedIn: true, usage: { week: window(10) }, live: true, shared: false, email: 'new@example.invalid' }, now);
  assert.equal(row.status, 'Ready');
  assert.equal(row.email, 'new@example.invalid');
});
