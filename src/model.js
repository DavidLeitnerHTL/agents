// Pure view-model code: snapshot (schema v1) in, what the window shows out. Runs in the browser and in node.

const STALE_MS = 45_000;
const QUIET_MS = 180_000;
const WORKERS = [['codexA', 'Codex A', 'codex'], ['codexB', 'Codex B', 'codex'], ['cosA', 'CoS A', 'cos'], ['cosB', 'CoS B', 'cos']];

const ms = iso => (iso ? Date.parse(iso) : NaN);

export function elapsed(startIso, nowMs) {
  const s = Math.max(0, Math.floor((nowMs - ms(startIso)) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  return `${Math.floor(s / 3600)}h ${String(Math.floor(s / 60) % 60).padStart(2, '0')}m`;
}

/** "quiet 4m" when a running agent made no tool call for 3 minutes, else null. */
export function quiet(lastToolIso, state, nowMs) {
  const since = nowMs - ms(lastToolIso);
  return state === 'run' && since >= QUIET_MS ? `quiet ${Math.floor(since / 60_000)}m` : null;
}

export const tone = pct => (pct >= 90 ? 'alert' : 'normal');

export function timeLabel(item, nowMs) {
  const q = quiet(item.lastToolAt, item.state, nowMs);
  if (q) return { text: q, tone: 'wait' };
  if (item.state === 'wait') return { text: 'waiting for you', tone: 'wait' };
  if (item.state !== 'run') return { text: 'idle', tone: 'faint' };
  return { text: elapsed(item.startedAt, nowMs), tone: 'normal' };
}

export const clock = iso => new Date(iso).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });

export function duration(run) {
  return elapsed(run.startedAt, ms(run.endedAt));
}

function limitOf(l) {
  if (!l) return null;
  return { pct: Math.round(l.fiveHour), week: Math.round(l.week), resetsAt: l.resetsAt && clock(l.resetsAt),
    tone: tone(l.fiveHour), weekTone: tone(l.week) };
}

function statusOf(agent, fallbackFor) {
  if (agent.state === 'limited') return [`Limited until ${agent.limitedUntil ? clock(agent.limitedUntil) : 'reset'}`, 'faint'];
  if (agent.state === 'off') return ['Off', 'faint'];
  const last = agent.last;
  if (last?.outcome === 'crashed') return [`Crashed ${clock(last.endedAt)}`, 'alert'];
  if (last?.outcome === 'failed') return [`Failed ${clock(last.endedAt)}`, 'alert'];
  if (fallbackFor && agent.state === 'ready') return [`Ready when ${fallbackFor} runs out`, 'faint'];
  if (last) return [`Last run ${last.title}`, 'faint'];
  return ['Idle', 'faint'];
}

function workerNode(key, name, kind, agent = { state: 'off' }, limit, runs = []) {
  const job = agent.state === 'run' && agent.job ? { ...agent.job, state: 'run' } : null;
  const [status, statusTone] = job ? [null, null] : statusOf(agent, kind === 'cos' ? name.replace('CoS', 'Codex') : null);
  let value = limit ? `${limit.pct} %` : '';
  if (kind === 'cos') value = job?.round ? `round ${job.round}${job.of ? `/${job.of}` : ''}` : agent.state === 'ready' ? 'ready' : agent.state;
  return { key, name, kind, state: agent.state, limit, job, value, status, statusTone, runs,
    chips: job ? [job.model, job.effort].filter(Boolean) : [] };
}

export function viewModel(snapshot, nowMs, range = 'hour') {
  if (!snapshot) return { stale: true, empty: true, header: { running: 0, waiting: 0 }, nodes: null, edges: [],
    timeline: timeline({}, {}, nowMs, range) };
  const stale = nowMs - ms(snapshot.updatedAt) > STALE_MS;
  const limits = snapshot.limits ?? {};
  const agents = snapshot.agents ?? {};
  const runs = snapshot.runsToday ?? {};
  const sessions = (snapshot.claude ?? []).map(s => ({ ...s, chips: [s.model, s.effort].filter(Boolean) }));
  const findings = snapshot.supervisor?.findingsToday;
  const nodes = {
    claude: { key: 'claude', name: 'Claude', kind: 'claude', limit: limitOf(limits.claude), sessions,
      value: limits.claude ? `${Math.round(limits.claude.fiveHour)} %` : '' },
    supervisor: { key: 'supervisor', name: 'Supervisor', kind: 'supervisor',
      findingsToday: Number.isSafeInteger(findings) && findings >= 0 ? findings : 0,
      open: snapshot.supervisor?.open ?? [] },
  };
  for (const [key, name, kind] of WORKERS)
    nodes[key] = workerNode(key, name, kind, agents[key], kind === 'codex' ? limitOf(limits[key]) : null, runs[key]);
  const running = sessions.filter(s => s.state === 'run').length + WORKERS.filter(([k]) => nodes[k].job).length;
  const waiting = sessions.filter(s => s.state === 'wait').length;
  const live = key => Boolean(nodes[key].job);
  const edges = [
    { from: 'claude', to: 'codexA', live: live('codexA'), fallback: false },
    { from: 'claude', to: 'codexB', live: live('codexB'), fallback: false },
    { from: 'codexA', to: 'cosA', live: live('cosA'), fallback: true },
    { from: 'codexB', to: 'cosB', live: live('cosB'), fallback: true },
    { from: 'cosA', to: 'supervisor', live: live('cosA'), fallback: false },
    { from: 'cosB', to: 'supervisor', live: live('cosB'), fallback: false },
  ];
  return { stale, empty: false, header: { running, waiting }, nodes, edges, timeline: timeline(snapshot, nodes, nowMs, range),
    range, nowMs };
}

function windowStart(nowMs, range) {
  if (range === 'today') {
    const d = new Date(nowMs);
    d.setHours(0, 0, 0, 0);
    return d.getTime();
  }
  return nowMs - 3_600_000;
}

function timeline(snapshot, nodes, nowMs, range) {
  const from = windowStart(nowMs, range);
  const clip = spans => spans
    .map(s => ({ fromMs: Math.max(from, s.fromMs), toMs: Math.min(nowMs, s.toMs), outcome: s.outcome }))
    .filter(s => s.toMs > s.fromMs);
  const claude = (snapshot.claudeSpans ?? []).map(s => ({ fromMs: ms(s.from), toMs: s.to ? ms(s.to) : nowMs, outcome: 'ok' }));
  const rows = [{ key: 'claude', label: 'Claude', kind: 'claude', spans: union(clip(claude)) }];
  for (const [key, label, kind] of WORKERS) {
    const { runs, job } = nodes[key] ?? {};
    const done = (runs ?? []).map(r => ({ fromMs: ms(r.startedAt), toMs: ms(r.endedAt), outcome: r.outcome }));
    const active = job ? [{ fromMs: ms(job.startedAt), toMs: nowMs, outcome: 'run' }] : [];
    rows.push({ key, label, kind, spans: clip([...done, ...active].sort((a, b) => a.fromMs - b.fromMs)) });
  }
  return { fromMs: from, toMs: nowMs, rows };
}

/** Sessions overlap; the Claude row shows when any of them worked. */
function union(spans) {
  const out = [];
  for (const s of spans.slice().sort((a, b) => a.fromMs - b.fromMs)) {
    const last = out.at(-1);
    if (last && s.fromMs <= last.toMs) last.toMs = Math.max(last.toMs, s.toMs);
    else out.push({ ...s });
  }
  return out;
}

const ISO = /^\d{4}-\d\d-\d\dT\d\d:\d\d/;

/** Moves every timestamp of a fixture so that it was published at `nowMs` (previews only). */
export function shiftTimes(snapshot, nowMs) {
  const delta = nowMs - ms(snapshot.updatedAt);
  const walk = v => {
    if (typeof v === 'string' && ISO.test(v)) return new Date(ms(v) + delta).toISOString();
    if (Array.isArray(v)) return v.map(walk);
    if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, walk(x)]));
    return v;
  };
  return walk(snapshot);
}
