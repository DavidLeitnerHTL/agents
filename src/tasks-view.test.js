import { test } from 'node:test';
import assert from 'node:assert/strict';
import { taskTitle, routeText, deliveryText } from './tasks-view.js';

test('a preset can name a task from its folder and first instruction', () => {
  assert.equal(taskTitle('{project}: {task}', 'C:\\Work\\Sample\\', 'Check the logs\nThen report'), 'Sample: Check the logs');
  assert.equal(taskTitle('{task}', '/work', '\n A {project} note '), 'A {project} note');
  assert.equal(Array.from(taskTitle('', '/work', '😀'.repeat(150))).length, 60);
  assert.equal(taskTitle('', 'D:/Work/Demo', 'Working directory: D:/Work/Demo\n# Task: Check logs.'), 'Check logs');
});

test('route shows the account, model family and effective effort', () => {
  assert.equal(routeText({ provider: 'codex', account: 'B', family: 'Sol', model: 'gpt-6.2-sol', effort: 'medium' }),
    'Codex B · Sol (gpt-6.2-sol) · Medium');
  assert.equal(routeText({ provider: 'chat', model: null, effort: 'high' }, true),
    'CoS · Latest ChatGPT · High');
  assert.equal(routeText({ provider: 'chat', model: null, effort: 'high' }), 'CoS');
});

test('queueing and an unverified outcome are distinct from confirmation', () => {
  assert.equal(deliveryText('queued'), 'Queued for the next turn');
  assert.equal(deliveryText('delivered'), 'Delivered to CoS');
  assert.equal(deliveryText('ended'), 'Worker ended before delivery');
  assert.equal(deliveryText('unknown'), 'Delivery could not be confirmed');
});
