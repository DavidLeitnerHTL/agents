import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, mkdir, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { enqueueCorrection } from '../src-tauri/src/tasks/queue.mjs';
import { codexExecutable } from '../src-tauri/src/tasks/worker.mjs';

async function fixture(t) {
  const state = await mkdtemp(join(tmpdir(), 'agents-queue-test-'));
  t.after(() => rm(state, { recursive: true, force: true }));
  await mkdir(join(state, 'workers'));
  const id = 'chat-example';
  const worker = { id, provider: 'chat', pid: process.pid, startedAt: new Date().toISOString() };
  const record = join(state, 'workers', `${id}.json`);
  await writeFile(record, JSON.stringify(worker));
  let pending = [];
  const enqueue = (text, beforeLock = () => {}) => enqueueCorrection({
    state, worker, text,
    withChatQueue: async (_file, action) => { await beforeLock(); return action(); },
    readChatQueue: () => pending,
    appendChatQueue: (_file, body) => {
      const entry = { id: 'queued-example', at: new Date().toISOString(), text: body };
      pending = [...pending, entry];
      return entry;
    },
  });
  return { state, worker, record, enqueue, setPending: entries => { pending = entries; } };
}

test('a follow-up uses the selected worker even if its record changes before the lock', async t => {
  const { enqueue, record, worker } = await fixture(t);
  await assert.rejects(enqueue('Check spacing', () => writeFile(record, JSON.stringify({
    ...worker, id: 'chat-other', title: worker.id,
  }))), /already stopped/);
});

test('a follow-up checks the full batch and returns its queue ID and predecessors', async t => {
  const { enqueue, setPending } = await fixture(t);
  setPending([{ text: 'Previous correction' }]);
  const queued = await enqueue('Check spacing');
  assert.equal(queued.id, 'queued-example');
  assert.deepEqual(queued.previous, ['Previous correction']);
  await assert.rejects(enqueue('Check spacing'), /already queued/);
  setPending([{ text: 'a'.repeat(60_000) }]);
  await assert.rejects(enqueue('b'.repeat(8000)), /queue is full/);
});

test('a follow-up rejects a queue directory that points outside Orchestra state', async t => {
  const { state, enqueue } = await fixture(t);
  const target = join(state, 'source');
  await mkdir(target);
  await writeFile(join(target, 'marker'), 'example');
  await symlink(target, join(state, 'chat-queue'), 'junction');
  await assert.rejects(enqueue('Check spacing'), /queue path/);
  assert.equal(await readFile(join(target, 'marker'), 'utf8'), 'example');
});

test('Windows launches resolve Codex shims without passing task paths to cmd.exe', async t => {
  const { state } = await fixture(t);
  const shim = join(state, 'codex.cmd');
  const entry = join(state, 'codex.js');
  const fallback = join(state, 'codex.exe');
  await writeFile(shim, 'synthetic shim');
  assert.equal(codexExecutable(shim, [], file => file === shim ? entry : undefined, fallback), entry);
  assert.equal(codexExecutable(shim, [], () => undefined, fallback), fallback);
  assert.equal(codexExecutable(undefined, [state], () => entry, fallback), entry);
  assert.equal(codexExecutable(undefined, ['.'], () => entry, fallback), fallback);
});

test('the launch wrapper preserves CLI arguments and exit status', async t => {
  const { state } = await fixture(t);
  const script = join(state, 'run-worker.mjs');
  const args = ['--title=Review this', '--dir=C:\\Sample & Work', '--prompt-file=C:\\Example\\task.txt'];
  await mkdir(join(state, 'lib'));
  await writeFile(join(state, 'lib', 'worker.mjs'), 'export function resolveCodexEntry() {}');
  await writeFile(script, 'console.log(JSON.stringify(process.argv.slice(2))); process.exitCode = 7;');
  const entry = await readFile(new URL('../src-tauri/src/tasks/worker.mjs', import.meta.url), 'utf8');
  const result = spawnSync(process.execPath, [
    '--input-type=module', '--eval', `${entry}\nawait main(...process.argv.slice(1));`, '--', script, ...args,
  ], { encoding: 'utf8' });
  assert.equal(result.status, 7, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), args);
});
