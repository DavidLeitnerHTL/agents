import assert from 'node:assert/strict';
import test from 'node:test';
import { entrySection, groupOf, subTabsHtml } from './sections.js';

test('every view belongs to one of four top tabs', () => {
  assert.deepEqual(['live', 'projects', 'tasks', 'runs', 'activity', 'tokens', 'accounts', 'nope'].map(groupOf),
    ['live', 'projects', 'projects', 'runs', 'runs', 'usage', 'usage', 'live']);
});

test('a top tab reopens its last section, else Needs you only when something needs you', () => {
  assert.deepEqual(entrySection('runs', 'runs:routing', 3), ['runs', 'routing', 'Routing']);
  assert.deepEqual(entrySection('runs', undefined, 2), ['activity', 'now', 'Needs you']);
  assert.deepEqual(entrySection('runs', undefined, 0), ['runs', 'receipts', 'Receipts']);
  assert.deepEqual(entrySection('usage', 'gone'), ['accounts', null, 'Accounts']);
  assert.deepEqual(entrySection('projects', 'tasks'), ['tasks', null, 'New task']);
});

test('sub tabs mark the current section', () => {
  const html = subTabsHtml('usage', 'tokens');
  assert.match(html, /data-section="accounts" aria-pressed="false">Accounts/);
  assert.match(html, /data-section="tokens" aria-pressed="true">Tokens/);
  assert.equal(subTabsHtml('live', 'live'), '');
});
