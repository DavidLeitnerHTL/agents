// V-Notch supplies one current job per slot. The separate Orchestra feed adds the others.
const SLOTS = [['codex', 'A'], ['codex', 'B'], ['cos', 'A'], ['cos', 'B']];
export const MAX_TIMELINE_ROWS = 8;
export const workerKey = id => `worker:${id}`;
const slotKey = (kind, account) => kind + account;
const accountName = (kind, account) => `${kind === 'codex' ? 'Codex' : 'CoS'} ${account}`;
const logOffset = id => /^log[-:](\d+)(?:$|:)/.exec(id)?.[1];
const newest = (a, b) => Date.parse(b.startedAt) - Date.parse(a.startedAt) || a.id.localeCompare(b.id);

function accountOf({ kind, account }) {
  const name = accountName(kind, account);
  return { kind, name, chip: kind === 'codex' ? account : name };
}

function sameCompletion(a, b) {
  return a.kind === b.kind && a.account === b.account && a.title === b.title &&
    a.project === b.project && a.outcome === b.outcome &&
    Math.abs(Date.parse(a.endedAt) - Date.parse(b.endedAt)) <= 3000 &&
    Math.abs(Date.parse(a.startedAt) - Date.parse(b.startedAt)) <= 3000;
}

function completions(snapshot, extra) {
  const published = SLOTS.flatMap(([kind, account]) =>
    (snapshot.runsToday?.[slotKey(kind, account)] ?? []).map(run => ({ ...run, kind, account })));
  const rows = new Map(extra.map(row => [row.id, row]));
  const claimed = new Set(published.map(row => row.id));
  for (const row of published) {
    if (rows.has(row.id)) {
      rows.set(row.id, row);
      continue;
    }
    // Both readers can independently reconstruct an id from the log offset.
    const offset = logOffset(row.id);
    const matching = extra.filter(run => !claimed.has(run.id) && sameCompletion(row, run) &&
      (Boolean(offset) !== Boolean(logOffset(run.id)) || (offset && offset === logOffset(run.id))));
    const alias = matching.find(run => offset && offset === logOffset(run.id)) ??
      (matching.length === 1 ? matching[0] : null);
    if (!alias) {
      rows.set(row.id, row);
      continue;
    }
    claimed.add(alias.id);
    const id = offset ? alias.id : row.id;
    rows.delete(alias.id);
    rows.set(id, { ...row, id });
  }
  return rows;
}

export function liveChats(snapshot, { active = [], completed = [], accounts: reports = {} } = {}) {
  const finished = completions(snapshot, completed);
  const jobs = new Map(active.map(job => [job.id, job]));
  for (const [kind, account] of SLOTS) {
    const agent = snapshot.agents?.[slotKey(kind, account)];
    if (agent?.state !== 'run' || !agent.job?.id) continue;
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
    const agent = snapshot.agents?.[key];
    return { key, ...accountOf(slot), limit: snapshot.limits?.[key] ?? reports[key],
      limited: agent?.state === 'limited', limitedUntil: agent?.limitedUntil ?? reports[key]?.limitedUntil };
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
    return [{ key: workerKey(chat.id), label: chat.title, kind: chat.kind, account: accountOf(chat), spans: [span] }];
  });
}
