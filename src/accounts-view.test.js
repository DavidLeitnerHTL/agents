import test from 'node:test';
import assert from 'node:assert/strict';
import { accountHtml, windowText, slotName, piHtml } from './accounts-view.js';

test('unknown limits and elapsed resets are not displayed as confirmed free capacity', () => {
  const now = Date.parse('2026-01-01T10:00:00Z');
  assert.equal(windowText(null, now), 'Not reported');
  assert.equal(windowText({ used: 100, resetsAt: '2026-01-01T09:00:00Z' }, now), 'Reset elapsed · awaiting report');
});

test('account text is escaped and only configured slots have management actions', () => {
  const html = accountHtml({ accounts: [
    { kind: 'codex', name: 'A', email: '<script>bad</script>', status: 'Ready', registered: true },
    { kind: 'codex', name: 'Default', status: 'Unknown', registered: false },
  ] });
  assert.ok(!html.includes('<script>'));
  assert.match(html, /data-slot="A"/);
  assert.ok(!html.includes('data-slot="Default"'));
});

test('slot names are explicit and cannot be CLI options', () => {
  assert.equal(slotName(' a-2 '), 'A-2');
  assert.equal(slotName('--list'), null);
  assert.equal(slotName('some folder'), null);
});

test('Pi login is offered only for installed signed-out providers', () => {
  const html = piHtml({host:'user@pi.example.invalid', reachable:true, codex:'signin', claude:'ready'});
  assert.match(html, /data-pi-provider="codex"/);
  assert.doesNotMatch(html, /data-pi-provider="claude"/);
  assert.doesNotMatch(piHtml({host:'user@pi.example.invalid', reachable:false}), /data-pi-provider/);
});
