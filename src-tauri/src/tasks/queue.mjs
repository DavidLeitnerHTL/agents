import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export async function enqueueCorrection({ state, worker, text, withChatQueue, readChatQueue, appendChatQueue }) {
  const { id, pid, startedAt } = worker;
  if (!/^chat-[a-zA-Z0-9_-]{1,115}$/.test(id)) throw new Error('Choose a running CoS worker.');
  const root = fs.realpathSync.native(state);
  const folder = path.join(root, 'chat-queue');
  fs.mkdirSync(folder, { recursive: true });
  if (path.relative(folder, fs.realpathSync.native(folder))) throw new Error('Invalid Orchestra queue path.');
  const queue = path.join(folder, `${id}.jsonl`);
  const checkQueue = () => {
    const stat = fs.lstatSync(queue, { throwIfNoEntry: false });
    if (stat && (!stat.isFile() || stat.nlink !== 1)) throw new Error('Invalid Orchestra queue path.');
  };

  return withChatQueue(queue, () => {
    let active;
    try {
      const record = path.join(root, 'workers', `${id}.json`);
      active = JSON.parse(fs.readFileSync(record, 'utf8').replace(/^\uFEFF/, ''));
    } catch { throw new Error('That CoS worker has already stopped.'); }
    if (active.id !== id || active.provider !== 'chat' || active.pid !== pid || active.startedAt !== startedAt)
      throw new Error('That CoS worker has already stopped.');
    if (active.queue && path.relative(path.resolve(state, 'chat-queue', `${id}.jsonl`), path.resolve(active.queue)))
      throw new Error('Invalid Orchestra queue path.');
    try { process.kill(pid, 0); }
    catch (error) { if (error.code !== 'EPERM') throw new Error('That CoS worker has already stopped.'); }
    checkQueue();
    let previous;
    try { previous = readChatQueue(queue).map(entry => entry.text); }
    catch { throw new Error('Could not read the worker’s queue.'); }
    if (previous.includes(text)) throw new Error('That correction is already queued for this worker.');
    // Leave room under CoS's 64,000 UTF-16 unit limit for numbering and Orchestra's continuation.
    const length = [...previous, text].reduce((sum, item, i) => sum + item.length + String(i + 1).length + 3, 0);
    if (length > 60_000) throw new Error('The follow-up queue is full. Wait for the next turn.');
    const { id: queueId, at } = appendChatQueue(queue, text);
    return { id: queueId, at, previous };
  });
}

async function main(scripts, state, id, pid, startedAt, input) {
  try {
    const { withChatQueue, readChatQueue, appendChatQueue } = await import(
      pathToFileURL(path.join(scripts, 'lib', 'chat-queue.mjs')).href
    );
    const text = fs.readFileSync(input, 'utf8');
    const result = await enqueueCorrection({
      state, worker: { id, pid: Number(pid), startedAt }, text, withChatQueue, readChatQueue, appendChatQueue,
    });
    console.log(JSON.stringify(result));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
