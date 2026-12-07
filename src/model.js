// Pure view-model code: snapshot (schema v1) in, what the window shows out. Runs in the browser and in node.
import { chatLanes, liveChats } from './live.js';

const STALE_MS = 45_000;
const QUIET_MS = 180_000;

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

export function timeLabel(item, nowMs, showElapsed = false) {
  const q = quiet(item.lastToolAt, item.state, nowMs);
  if (q) return { text: showElapsed ? `${elapsed(item.startedAt, nowMs)} · ${q}` : q, tone: 'wait' };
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

// Worker runs that ended since local midnight, newest first.
export function todayRuns(finished, nowMs) {
  const start = new Date(nowMs);
  start.setHours(0, 0, 0, 0);
  const runs = finished.filter(run => ms(run.endedAt) >= start.getTime() && ms(run.endedAt) <= nowMs)
    .sort((a, b) => ms(b.endedAt) - ms(a.endedAt));
  const failed = runs.filter(run => run.outcome === 'failed' || run.outcome === 'crashed').length;
  return { total: runs.length, failed, recent: runs.slice(0, 3) };
}

// Chips show the 5-hour window and, when reported, the week.
function chipLimit(l) {
  if (!Number.isFinite(l?.fiveHour)) return null;
  const week = Number.isFinite(l.week) ? Math.round(l.week) : null;
  return { pct: Math.round(l.fiveHour), tone: tone(l.fiveHour), week, weekTone: week === null ? null : tone(l.week),
    resetsAt: l.resetsAt ? clock(l.resetsAt) : null };
}

export function viewModel(snapshot, nowMs, range = 'hour', orchestra) {
  const hasSnapshot = Boolean(snapshot);
  snapshot ??= {};
  const stale = !(nowMs - ms(snapshot.updatedAt) <= STALE_MS);
  const limits = snapshot.limits ?? {};
  const { chats, groups, accounts, finished } = liveChats(snapshot, orchestra, nowMs, stale);
  const sessions = (snapshot.claude ?? []).map(s => ({ ...s, titleInfo: orchestra?.claudeTitles?.[s.id],
    chips: [s.model, s.effort].filter(Boolean) }));
  const findings = snapshot.supervisor?.findingsToday;
  const nodes = hasSnapshot ? {
    claude: { key: 'claude', name: 'Claude', kind: 'claude', limit: limitOf(limits.claude), sessions,
      value: limits.claude ? `${Math.round(limits.claude.fiveHour)} %` : '' },
    supervisor: { key: 'supervisor', name: 'Supervisor', kind: 'supervisor',
      findingsToday: Number.isSafeInteger(findings) && findings >= 0 ? findings : 0,
      open: snapshot.supervisor?.open ?? [] },
  } : {};
  for (const chat of chats) nodes[chat.key] = chat;
  const running = (stale ? 0 : sessions.filter(s => s.state === 'run').length) + chats.length;
  const waiting = stale ? 0 : sessions.filter(s => s.state === 'wait').length;
  return { stale, header: { running, waiting }, nodes, groups,
    accounts: [
      ...(nodes.claude?.limit && !stale ? [{ key: 'claude', kind: 'claude', name: 'Claude', limit: limits.claude }] : []),
      ...(hasSnapshot || orchestra?.active?.length || Object.keys(orchestra?.accounts ?? {}).length ? accounts : []),
    ].map(account => ({ ...account, limit: chipLimit(account.limit) })),
    today: todayRuns(finished, nowMs), timeline: timeline(snapshot, chats, finished, nowMs, range), nowMs };
}

function windowStart(nowMs, range) {
  if (range === 'today') {
    const d = new Date(nowMs);
    d.setHours(0, 0, 0, 0);
    return d.getTime();
  }
  return nowMs - 3_600_000;
}

function timeline(snapshot, chats, finished, nowMs, range) {
  const from = windowStart(nowMs, range);
  const clip = spans => spans
    .map(s => ({ fromMs: Math.max(from, s.fromMs), toMs: Math.min(nowMs, s.toMs), outcome: s.outcome }))
    .filter(s => s.toMs > s.fromMs);
  const claude = (snapshot.claudeSpans ?? []).map(s => ({ fromMs: ms(s.from), toMs: s.to ? ms(s.to) : nowMs, outcome: 'ok' }));
  const rows = [{ key: 'claude', label: 'Claude', kind: 'claude', spans: union(clip(claude)) }];
  return { fromMs: from, toMs: nowMs, rows: [...rows, ...chatLanes(chats, finished, from, nowMs)] };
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
