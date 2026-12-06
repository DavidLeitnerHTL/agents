import { resolveTitle } from './titles.js';

// V-Notch supplies one current job per slot. The separate Orchestra feed adds the others.
const SLOTS = [['codex', 'A'], ['codex', 'B'], ['cos', 'A'], ['cos', 'B']];
export const MAX_TIMELINE_ROWS = 8;
export const workerKey = id => `worker:${id}`;
const slotKey = (kind, account) => kind + account;
const accountName = (kind, account) => `${kind === 'codex' ? 'Codex' : 'CoS'} ${account}`;
const logOffset = id => /^log[-:](\d+)(?:$|:)/.exec(id)?.[1];
const newest = (a, b) => Date.parse(b.startedAt) - Date.parse(a.startedAt) || a.id.localeCompare(b.id);
const completionKey = ({ kind, account, title, project, outcome }) => JSON.stringify([kind, account, title, project, outcome]);

function accountOf({ kind, account }) {
  const name = accountName(kind, account);
  return { kind, name, chip: kind === 'codex' ? account : name };
}

function completions(snapshot, extra) {
  const published = SLOTS.flatMap(([kind, account]) =>
    (snapshot.runsToday?.[slotKey(kind, account)] ?? []).map(run => ({ ...run, kind, account })));
  const rows = new Map(extra.map(row => [row.id, row]));
  const claimed = new Set(published.map(row => row.id));
  const byLogOffset = new Map();
  const byMetadata = new Map();
  for (const row of extra) {
    const offset = logOffset(row.logId ?? row.id);
    if (offset) byLogOffset.set(offset, row);
    const key = completionKey(row);
    if (!byMetadata.has(key)) byMetadata.set(key, []);
    byMetadata.get(key).push(row);
  }
  for (const row of published) {
    if (rows.has(row.id)) {
      rows.set(row.id, { ...row, titleInfo: rows.get(row.id).titleInfo });
      continue;
    }
    const offset = logOffset(row.id);
    const sameEntry = byLogOffset.get(offset);
    const matching = (byMetadata.get(completionKey(row)) ?? []).filter(run =>
      !claimed.has(run.id) && !run.logId && Boolean(offset) !== Boolean(logOffset(run.id)) &&
      Math.abs(Date.parse(row.endedAt) - Date.parse(run.endedAt)) <= 3000 &&
      Math.abs(Date.parse(row.startedAt) - Date.parse(run.startedAt)) <= 3000);
    const alias = sameEntry && !claimed.has(sameEntry.id) && Date.parse(row.endedAt) === Date.parse(sameEntry.endedAt)
      ? sameEntry : (matching.length === 1 ? matching[0] : null);
    if (!alias) {
      rows.set(row.id, row);
      continue;
    }
    claimed.add(alias.id);
    const id = offset ? alias.id : row.id;
    rows.delete(alias.id);
    rows.set(id, { ...row, id, titleInfo: alias.titleInfo });
  }
  return rows;
}

export function liveChats(snapshot, { active = [], completed = [], accounts: reports = {} } = {}, nowMs, stale) {
  const finished = completions(snapshot, completed);
  const jobs = new Map(active.map(job => [job.id, job]));
  for (const [kind, account] of SLOTS) {
    const agent = snapshot.agents?.[slotKey(kind, account)];
    if (stale || agent?.state !== 'run' || !agent.job?.id) continue;
    const local = jobs.get(agent.job.id);
    jobs.set(agent.job.id, { ...local, ...agent.job, kind, account,
      lastToolAt: agent.job.lastToolAt ?? local?.lastToolAt });
  }
  const chats = [...jobs.values()].filter(job => !finished.has(job.id)).sort(newest).map(job => ({
    key: workerKey(job.id), kind: job.kind, account: accountOf(job), job: { ...job, state: 'run' },
    chips: [job.model, job.effort].filter(Boolean),
  }));
  const groups = [['codex', 'Codex'], ['cos', 'CoS']].map(([kind, name]) =>
    ({ kind, name, chats: chats.filter(chat => chat.kind === kind) })).filter(group => group.chats.length);
  const slots = new Map([...SLOTS, ...[...Object.values(reports), ...jobs.values()].map(({ kind, account }) => [kind, account])]
    .map(([kind, account]) => [slotKey(kind, account), { kind, account }]));
  const accounts = [...slots.entries()].map(([key, slot]) => {
    const agent = stale ? null : snapshot.agents?.[key];
    const published = stale ? null : snapshot.limits?.[key];
    const limit = Number.isFinite(published?.fiveHour) && (!published.resetsAt || Date.parse(published.resetsAt) > nowMs)
      ? published : reports[key];
    const limitedUntil = [agent?.limitedUntil, reports[key]?.limitedUntil]
      .filter(at => Date.parse(at) > nowMs).sort((a, b) => Date.parse(b) - Date.parse(a))[0] ?? null;
    return { key, ...accountOf(slot), limit, limitedUntil, limited: agent?.state === 'limited' && !agent.limitedUntil };
  });
  return { accounts, chats, groups, finished: [...finished.values()] };
}

export function chatLanes(chats, finished, fromMs, toMs) {
  const active = chats.map(({ job }) => ({ ...job, outcome: 'run' }));
  return [...finished, ...active].sort(newest).flatMap(chat => {
    const start = Date.parse(chat.startedAt);
    const end = chat.outcome === 'run' ? toMs : Date.parse(chat.endedAt);
    const span = { fromMs: Math.max(fromMs, start), toMs: Math.min(toMs, end), outcome: chat.outcome };
    if (span.toMs <= span.fromMs || !Number.isFinite(span.toMs - span.fromMs)) return [];
    const { text, original } = resolveTitle(chat, 'Orchestra run');
    return [{ key: workerKey(chat.id), label: text, original, kind: chat.kind, account: accountOf(chat), spans: [span] }];
  });
}
