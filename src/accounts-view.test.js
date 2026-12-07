import test from 'node:test';
import assert from 'node:assert/strict';
import { accountHtml, connectAccounts, updateText, windowText, slotName, piHtml } from './accounts-view.js';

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

test('the update label gives the cached age while a probe is pending', () => {
  const now = Date.parse('2026-01-01T10:00:00Z');
  assert.equal(updateText('2026-01-01T09:57:00Z', true, now), 'Updated 3 min ago · refreshing…');
  assert.equal(updateText('2026-01-01T10:00:00Z', false, now), 'Updated just now');
  assert.equal(updateText(null, true, now), '');
});

test('idle prefetch and opening share probes, paint cached cards immediately, and save successful updates', async t => {
  const root = new Map();
  const elements = {
    getElementById(id) {
      if (!root.has(id)) root.set(id, {
        addEventListener() {}, contains: () => false, getClientRects: () => [],
        querySelectorAll: () => [], querySelector: () => ({}), classList: { toggle() {} },
      });
      return root.get(id);
    },
    addEventListener() {},
  };
  const checkedAt = new Date(Date.now() - 180_000).toISOString();
  const stored = new Map([
    ['agents.accounts.dashboard.v1', JSON.stringify({ checkedAt, accounts: [{ kind: 'codex', name: 'A' }] })],
    ['agents.accounts.pi.v1', JSON.stringify({ checkedAt, host: 'user@pi', reachable: true, codex: 'ready' })],
  ]);
  let prefetch;
  for (const [name, value] of Object.entries({
    document: elements,
    localStorage: { getItem: key => stored.get(key), setItem: (key, data) => stored.set(key, data) },
    requestIdleCallback: callback => { prefetch = callback; },
  })) {
    const old = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, value });
    t.after(() => old ? Object.defineProperty(globalThis, name, old) : delete globalThis[name]);
  }
  const calls = new Map();
  const invoke = t.mock.fn(command => {
    const deferred = Promise.withResolvers();
    calls.set(command, deferred);
    return deferred.promise;
  });
  const show = connectAccounts(invoke);
  t.after(() => show(false));
  prefetch();
  show(true);
  assert.equal(invoke.mock.callCount(), 2);
  assert.match(root.get('account-list').innerHTML, /Codex A/);
  assert.match(root.get('account-pi-details').innerHTML, /Signed in/);
  assert.equal(root.get('account-checked').textContent, 'Updated 3 min ago · refreshing…');
  assert.equal(root.get('account-pi-checked').textContent, 'Updated 3 min ago · refreshing…');

  const fresh = { checkedAt: new Date().toISOString(), accounts: [{ kind: 'codex', name: 'B' }] };
  calls.get('accounts_dashboard').resolve(fresh);
  calls.get('accounts_pi_status').reject(Error('offline'));
  await Promise.resolve();
  assert.match(root.get('account-list').innerHTML, /Codex B/);
  assert.equal(root.get('account-checked').textContent, 'Updated just now');
  assert.deepEqual(JSON.parse(stored.get('agents.accounts.dashboard.v1')), fresh);
  assert.match(root.get('account-pi-details').innerHTML, /Signed in/);
  assert.match(root.get('account-pi-checked').textContent, /refresh failed/);
  assert.equal(JSON.parse(stored.get('agents.accounts.pi.v1')).checkedAt, checkedAt);
});
