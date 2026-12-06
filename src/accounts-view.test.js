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

test('a failed refresh is not presented as an endless initial check or current readiness', () => {
  const now = Date.parse('2026-01-01T10:00:00Z');
  const error = accountHtml(null, now, 'Read failed <example>');
  assert.match(error, /Read failed &lt;example&gt;/);
  assert.doesNotMatch(error, /Checking local accounts/);
  const data = { checkedAt: '2026-01-01T09:00:00Z', accounts: [{kind:'codex', name:'A', status:'Ready', registered:true, live:true}] };
  const stale = accountHtml(data, now);
  assert.match(stale, /Last report is stale/);
  assert.doesNotMatch(stale, />Ready</);
  assert.match(piHtml(null, 'Status failed'), /Status failed/);
  assert.doesNotMatch(piHtml(null, 'Status failed'), /Configure the existing SSH destination/);
});

test('a current dashboard does not display ready after a reported limit resets', () => {
  const now = Date.parse('2026-01-01T10:00:00Z');
  const data = { checkedAt: new Date(now - 1000).toISOString(), accounts: [{
    kind: 'codex', name: 'A', registered: true, loggedIn: true, status: 'Ready', live: true,
    fiveHour: { used: 30, resetsAt: new Date(now - 1000).toISOString() },
    week: { used: 20, resetsAt: new Date(now + 60000).toISOString() },
  }] };
  assert.doesNotMatch(accountHtml(data, now), />Ready</);
  assert.match(accountHtml(data, now), />Unknown</);
  assert.match(accountHtml({ ...data, checkedAt: null }, now), /Last report is stale/);
});

test('a stale dashboard cannot authorize account changes from its old rows', () => {
  const now = Date.parse('2026-01-01T10:00:00Z');
  const html = accountHtml({ checkedAt: '2026-01-01T09:00:00Z', accounts: [
    {kind:'codex', name:'A', registered:true, loggedIn:true, status:'Ready'},
    {kind:'cos', name:'B', status:'Ready'},
  ] }, now);
  for (const action of ['prefer', 'replace', 'remove']) {
    assert.match(html, new RegExp('data-account-action="' + action + '" disabled'));
  }
  assert.doesNotMatch(html, /data-account-action="cos" disabled/);
});
