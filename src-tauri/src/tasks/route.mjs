import { pathToFileURL } from 'node:url';
import path from 'node:path';

const [root, effort] = process.argv.slice(1);
const load = name => import(pathToFileURL(path.join(root, 'lib', name)).href);
const { listAccounts, exhaustedUntil, pickAccount } = await load('codex-accounts.mjs');
const { resolveCodexModel } = await load('codex-models.mjs');
const { chatStatus, listCosInstances } = await load('cos-instances.mjs');

const chat = chatStatus();
const accounts = chat.accounts ?? [{ name: listCosInstances()[0].name, status: chat.status, until: chat.until }];
// The initial branch in runWorker. CoS reserves a slot and probes its models only at launch.
const useChat = listAccounts().every(slot => exhaustedUntil(slot.name)) && chat.status !== 'exhausted';
const codex = !useChat && pickAccount();
const route = useChat
  ? { provider: 'chat', effort: 'high' }
  : { provider: 'codex', account: codex?.primary ? null : codex?.name, family: 'Sol', model: resolveCodexModel(), effort };
console.log(JSON.stringify({ route, chatStatus: chat.status, chatAccounts: accounts }));
