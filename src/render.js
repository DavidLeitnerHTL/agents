// HTML builders for the window. Strings only, so node can test them.
import { clock, elapsed, timeLabel } from './model.js';
import { MAX_TIMELINE_ROWS } from './live.js';
import { resolveTitle } from './titles.js';

export const COLORS = { claude: '#e6c88f', codex: '#8fa9c4', cos: '#a19bd2', supervisor: '#9dbdb1', wait: '#d6b07e', alert: '#d2857e', ok: '#9dbdb1' };

export const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);

export const glyph = {
  claude: (c, s = 16) => `<svg class="glyph" viewBox="0 0 16 16" width="${s}" height="${s}" aria-hidden="true"><g stroke="${c}" stroke-width="1.6" stroke-linecap="round">${[0, 30, 60, 90, 120, 150].map(a => `<path d="M8 2.2v11.6" transform="rotate(${a} 8 8)"/>`).join('')}</g></svg>`,
  codex: (c, s = 16) => `<svg class="glyph" viewBox="0 0 16 16" width="${s}" height="${s}" aria-hidden="true"><path d="M8 1.8l5.4 3.1v6.2L8 14.2l-5.4-3.1V4.9z" fill="none" stroke="${c}" stroke-width="1.5" stroke-linejoin="round"/><path d="M6.2 6.6L8 8l-1.8 1.4M9 9.6h1.6" fill="none" stroke="${c}" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>`,
  cos: (c, s = 16) => `<svg class="glyph" viewBox="0 0 16 16" width="${s}" height="${s}" aria-hidden="true"><path d="M3 4.2c0-1 .8-1.7 1.7-1.7h6.6c1 0 1.7.8 1.7 1.7v4.6c0 1-.8 1.7-1.7 1.7H7.4L4.6 13v-2.5c-.9 0-1.6-.8-1.6-1.7z" fill="none" stroke="${c}" stroke-width="1.5" stroke-linejoin="round"/></svg>`,
  supervisor: (c, s = 16) => `<svg class="glyph" viewBox="0 0 16 16" width="${s}" height="${s}" aria-hidden="true"><path d="M8 1.8l5 1.9v3.8c0 3.1-2.1 5.6-5 6.7-2.9-1.1-5-3.6-5-6.7V3.7z" fill="none" stroke="${c}" stroke-width="1.5" stroke-linejoin="round"/><path d="M5.8 8l1.6 1.6 2.9-3" fill="none" stroke="${c}" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>`,
};

const timeSpan = (item, nowMs, showElapsed = false) => {
  const t = timeLabel(item, nowMs, showElapsed);
  return `<span class="time tone-${t.tone}" data-time="${esc(item.id)}" data-state="${esc(item.state)}" data-start="${esc(item.startedAt)}"${showElapsed ? ' data-elapsed' : ''}>${esc(t.text)}</span>`;
};
const title = ({ text, original }) => `<div class="title" title="${esc(original)}">${esc(text)}</div>`;
export const originalTitleHtml = ({ text, original }) => original && original.trim() !== text
  ? `<details class="original-title"><summary>Original text</summary><pre tabindex="0">${esc(original)}</pre></details>` : '';
const meta = (text, item, now, showElapsed) => `<span class="meta"><span title="${esc(text)}">${esc(text)}</span>${timeSpan(item, now, showElapsed)}</span>`;
const accountTag = (account, short = false) =>
  `<span class="account-chip ${account.kind}" title="${esc(account.name)}">${esc(short ? account.chip : account.name)}</span>`;

const rim = (limit, color) => limit?.pct > 0
  ? `<svg class="rim" aria-hidden="true"><rect x="1" y="1" pathLength="100" stroke="${limit.tone === 'alert' ? COLORS.alert : color}" stroke-dasharray="${limit.pct} 100"/></svg>` : '';

const value = node => {
  if (!node.limit) return `<span class="val">${esc(node.value)}</span>`;
  const week = node.limit.weekTone === 'alert' ? `<i class="week-dot" title="Week ${node.limit.week} %"></i>` : '';
  return `<span class="val num tone-${node.limit.tone}" title="5-hour window, resets ${esc(node.limit.resetsAt)}. Week ${node.limit.week} %.">${week}<span><span data-metric="${node.key}-limit" data-value="${node.limit.pct}">${node.limit.pct}</span> %</span></span>`;
};

function claudeNode(n, vm) {
  const color = COLORS.claude;
  const sessions = n.sessions.length ? n.sessions.map(s => `
    <div class="session${s.state === 'idle' ? ' idle' : ''}" data-motion-row="session:${esc(s.id)}">
      ${title(resolveTitle(s, 'Claude session'))}${meta([s.project, ...s.chips].join('  '), s, vm.nowMs)}
    </div>`).join('') : '<div class="status tone-faint">No sessions</div>';
  return `<div class="node claude" role="button" tabindex="0" aria-controls="inspector" aria-pressed="false" data-node="claude" style="--accent:${color}">
    ${rim(n.limit, color)}
    <div class="head">${glyph.claude(color)}<span class="name">Claude</span>${value(n)}</div>${sessions}</div>`;
}

function workerNode(n, vm) {
  const color = COLORS[n.kind];
  const { job } = n;
  const { text, original } = resolveTitle(job, 'Orchestra run');
  const round = job.round ? `round ${job.round}${job.of ? `/${job.of}` : ''}` : '';
  const model = [...n.chips, round].filter(Boolean).join(' · ');
  return `<button type="button" class="node worker ${n.kind}" aria-controls="inspector" aria-pressed="false"
    data-node="${esc(n.key)}" data-motion-row="${esc(n.key)}" style="--accent:${color}">
    <span class="head"><span class="title" title="${esc(original)}">${esc(text)}</span>${accountTag(n.account, true)}</span>
    ${meta(job.project, job, vm.nowMs, true)}
    ${model ? `<span class="worker-model" title="${esc(model)}">${esc(model)}</span>` : ''}</button>`;
}

function supervisorNode(n) {
  const open = n.open.length ? `<div class="status tone-wait">${n.open.length} open</div>` : '';
  return `<div class="node supervisor${n.findingsToday ? '' : ' dim'}" role="button" tabindex="0" aria-controls="inspector" aria-pressed="false" data-node="supervisor" style="--accent:${COLORS.supervisor}">
    <div class="head">${glyph.supervisor(COLORS.supervisor)}<span class="name">Supervisor</span></div>
    <div class="findings"><b class="num" data-metric="findings" data-value="${n.findingsToday}">${n.findingsToday}</b><span>findings today</span></div>${open}</div>`;
}

function todayNode(t) {
  const runs = t.recent.map(run => {
    const bad = run.outcome === 'failed' || run.outcome === 'crashed';
    const title = resolveTitle({ ...run, titleInfo: { workerTitle: run.title, ...run.titleInfo } }, 'Worker run');
    return `<li><i style="background:${bad ? COLORS.alert : COLORS.ok}" aria-label="${bad ? 'Failed' : 'Completed'}"></i>
      <span title="${esc(title.original)}">${esc(title.text)}</span><time class="num">${esc(clock(run.endedAt))}</time></li>`;
  }).join('');
  return `<div class="node today" data-node="today" aria-label="Worker runs today">
    <div class="head"><span class="name">Today</span></div>
    <div class="findings"><b class="num">${t.total}</b><span>${t.total === 1 ? 'run' : 'runs'}${t.failed
      ? ` · <span class="tone-alert">${t.failed} failed</span>` : ''}</span></div>
    <ul class="today-runs">${runs}</ul></div>`;
}

export function boardHtml(vm) {
  const n = vm.nodes;
  const groups = vm.groups.map(group => `<section class="worker-group" aria-labelledby="group-${group.kind}">
    <h2 id="group-${group.kind}">${glyph[group.kind](COLORS[group.kind], 14)}${group.name}</h2>
    <div class="worker-grid">${group.chats.map(chat => workerNode(chat, vm)).join('')}</div></section>`).join('');
  const today = vm.today?.total ? todayNode(vm.today) : '';
  return (n.claude ? `<div class="live-anchors">${claudeNode(n.claude, vm)}${supervisorNode(n.supervisor)}${today}</div>` : '') +
    (groups ? `<div class="live-groups">${groups}</div>` : '');
}

export function accountsHtml(vm) {
  return vm.accounts.map(({ key, kind, name, limit, limited, limitedUntil }) => {
    const status = limitedUntil ? `Limited until ${clock(limitedUntil)}` : limited ? 'Limited' : '';
    const hint = limit && [`5-hour window ${limit.pct} %${limit.resetsAt ? `, resets ${limit.resetsAt}` : ''}`,
      limit.week !== null && `week ${limit.week} %`].filter(Boolean).join(' · ');
    const quota = limit ? `<span class="num tone-${limit.tone}" title="${esc(hint)}">${limit.pct}%</span>${limit.week === null ? ''
      : `<span class="chip-week num tone-${limit.weekTone}" title="${esc(hint)}">W ${limit.week}%</span>`}` : '';
    return `<button type="button" class="account-chip ${kind}" data-live-account="${esc(key)}" title="Open Accounts">
      <span>${esc(name)}</span>${quota}${status ? `<span class="tone-wait">${esc(status)}</span>` : ''}</button>`;
  }).join('');
}

export function headerHtml(vm) {
  const { running, waiting } = vm.header;
  const idle = vm.stale ? 'Waiting for V-Notch' : !running && !waiting ? 'Nothing running' : '';
  return (idle ? `<span class="state"><i style="background:#61666e"></i>${idle}</span>` : '') +
    (running ? `<span class="state"><i style="background:${COLORS.ok}"></i><span><span class="num" data-metric="running" data-value="${running}">${running}</span> running</span></span>` : '') +
    (waiting ? `<span class="state"><i style="background:${COLORS.wait}"></i><span><span class="num" data-metric="waiting" data-value="${waiting}">${waiting}</span> waiting for you</span></span>` : '');
}

export function timelineHtml(vm, expanded = false) {
  const { fromMs, toMs, rows } = vm.timeline;
  const width = toMs - fromMs;
  const span = (s, kind) => {
    const color = s.outcome === 'crashed' || s.outcome === 'failed' ? COLORS.alert : COLORS[kind];
    const outcome = { run: 'Running', ok: 'Completed', failed: 'Failed', crashed: 'Crashed' }[s.outcome];
    const label = `${outcome}, ${clock(s.fromMs)}–${clock(s.toMs)} (${elapsed(new Date(s.fromMs).toISOString(), s.toMs)})`;
    return `<i class="${s.outcome === 'run' ? 'now' : ''}" role="img" aria-label="${esc(label)}" title="${esc(label)}" style="left:${((s.fromMs - fromMs) / width * 100).toFixed(3)}%;width:${Math.max(0.4, (s.toMs - s.fromMs) / width * 100).toFixed(3)}%;background:${color};color:${color}"></i>`;
  };
  const ticks = [0, 1, 2, 3].map(i => `<span>${clock(new Date(fromMs + width * i / 4).toISOString())}</span>`).join('') + '<span>now</span>';
  const visible = expanded ? rows : rows.slice(0, MAX_TIMELINE_ROWS);
  const more = rows.length - MAX_TIMELINE_ROWS;
  const fold = more > 0 ? `<button type="button" class="btn timeline-fold" data-timeline-fold
    aria-expanded="${expanded}" aria-controls="timeline-rows">${expanded ? 'Show fewer' : `+${more} more`}</button>` : '';
  return `<div class="timeline-rows" id="timeline-rows"${expanded && more > 0 ? ' tabindex="0" role="region" aria-label="Timeline lanes"' : ''}>
    ${visible.map(r => `<div class="row"><span class="label"><span title="${esc(r.original ?? r.label)}">${esc(r.label)}</span>${r.account ? accountTag(r.account) : ''}</span>
      <div class="track">${r.spans.map(s => span(s, r.kind)).join('')}</div></div>`).join('')}</div>
    <div class="axis"><span>${fold}</span><div>${ticks}</div></div>`;
}

const buttons = (id, kinds) => `<div class="actions">${kinds.map(([kind, label]) =>
  `<button class="btn" data-action="${kind}" data-id="${esc(id)}">${label}</button>`).join('')}</div>`;

export function inspectorHtml(vm, key, error) {
  const n = vm.nodes?.[key];
  if (!n) return '';
  const color = COLORS[n.kind];
  const close = `<button class="icon-btn close" data-close aria-label="Close" title="Close (Esc)"><svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8m0-8-8 8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg></button>`;
  const limitLine = n.limit ? `5-hour window ${n.limit.pct} %, resets ${esc(n.limit.resetsAt)}. Week ${n.limit.week} %.` : '';
  const name = n.job ? resolveTitle(n.job, 'Orchestra run') : { text: n.name, original: n.name };
  let sub = limitLine, stats = '', body = '';
  if (n.kind === 'claude') {
    body = `<h3>Sessions</h3>` + (n.sessions.map(s => {
      const sessionTitle = resolveTitle(s, 'Claude session');
      return `<div class="item" data-motion-row="session:${esc(s.id)}">
        ${title(sessionTitle)}${meta([s.project, ...s.chips].join('  '), s, vm.nowMs)}
        ${originalTitleHtml(sessionTitle)}
        ${buttons(s.id, [['focus', 'Open'], ['transcript', 'Transcript']])}</div>`;
    }).join('') || '<p class="empty">No sessions right now.</p>');
  } else if (n.kind === 'supervisor') {
    sub = 'Checks every round a CoS chat delivers.';
    stats = `<div class="stats"><div><b class="num">${n.findingsToday}</b><span>findings today</span></div><div><b class="num">${n.open.length}</b><span>open</span></div></div>`;
    body = `<h3>Open findings</h3>` + (n.open.map(f => `<div class="run"><i style="background:${COLORS.wait}"></i><span>${esc(f)}</span><span></span></div>`).join('') || '<p class="empty">Nothing open.</p>');
  } else {
    sub = accountTag(n.account);
    body = `<div class="item" data-motion-row="${esc(n.key)}">
        ${meta([n.job.project, ...n.chips].filter(Boolean).join(' · '), n.job, vm.nowMs, true)}
        ${originalTitleHtml(name)}
        ${buttons(n.job.id, [['focus', 'Open'], ['transcript', 'Transcript'], ['stop', 'Stop']])}
        ${n.kind === 'cos' ? `<div class="actions"><button type="button" class="btn" data-follow-up="${esc(n.job.id)}">Follow-up</button></div>` : ''}</div>`;
  }
  const err = error ? `<p class="action-error" role="alert">${esc(error)}</p>` : '';
  return `${close}<h2>${glyph[n.kind](color, 20)}<span title="${esc(name.original)}">${esc(name.text)}</span></h2>${sub ? `<p class="sub">${sub}</p>` : ''}${stats}${err}<div class="scroll">${body}</div>`;
}
