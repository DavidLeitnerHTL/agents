import { clock } from './model.js';
import { esc, originalTitleHtml } from './render.js';
import { loadingLines } from './motion.js';
import { resolveTitle } from './titles.js';

const dayFormat = new Intl.DateTimeFormat('en-US', {
  weekday: 'short', month: 'short', day: 'numeric', year: 'numeric', timeZone: 'UTC',
});
const resetFormat = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
const eventLabels = { waiting: 'Waiting', finished: 'Finished', failed: 'Failed', reset: 'Limit reset', fallback: 'Fallback to CoS', finding: 'Review finding' };
const actions = { focus: 'Focus', cos: 'Focus CoS', details: 'Open details' };
const findingPrefix = 'Review finding · ';

function time(at, format = clock) {
  return Number.isFinite(Date.parse(at))
    ? `<time class="num" datetime="${esc(at)}" title="${esc(resetFormat.format(new Date(at)))}">${esc(format(at))}</time>`
    : '';
}

const meta = (row, fallback = '') => [row.project || fallback, row.source].filter(Boolean).map(esc).join(' · ');

export function needsHtml(rows, opened = new Set(), errors = new Map(), pending = new Set()) {
  const tools = rows.length > 1 ? `<div class="activity-tools">
      <button type="button" class="btn activity-dismiss" data-dismiss-all>Dismiss all</button></div>` : '';
  return rows.length ? `${tools}<ul class="activity-list">${rows.map(row => {
    const show = opened.has(row.id);
    const action = actions[row.action] ?? actions.details;
    const title = row.members ? { text: row.title, original: row.title } : resolveTitle(row);
    if (row.members) row = { ...row, detail: row.members.map(member => resolveTitle(member).text).join(' · ') };
    const worker = row.reason.startsWith(findingPrefix) ? row.reason.slice(findingPrefix.length) : '';
    const reason = worker ? findingPrefix + resolveTitle({ title: worker, titleInfo: { workerTitle: worker } }).text : row.reason;
    return `<li class="activity-row row" data-motion-row="need:${esc(row.id)}">
      <div class="activity-main">
        <h2 title="${esc(title.original)}">${esc(title.text)}</h2>
        <p>${meta(row, 'No project')}</p>
        
        ${show ? `<p class="activity-detail">${esc(row.detail)}</p>` : ''}
        ${errors.has(row.id) ? `<p class="tone-alert" role="status">${esc(errors.get(row.id))}</p>` : ''}
      </div>
      <div class="activity-state">
        <p class="${reason.startsWith('Waiting') ? 'tone-wait' : ''}"${worker ? ` title="${esc(worker)}"` : ''}>${esc(reason)}</p>
        ${time(row.at, at => resetFormat.format(new Date(at)))}
      </div>
      <div class="activity-actions">
        <button type="button" class="btn" data-need="${esc(row.id)}"
          ${row.action === 'details' ? `aria-expanded="${show}"` : ''}${pending.has(row.id) ? ' disabled' : ''}>
          ${show ? 'Close details' : action}
        </button>
      <button type="button" class="btn activity-dismiss" data-dismiss="${esc(row.id)}"
          aria-label="Dismiss ${esc(title.text)}"${pending.has(row.id) ? ' disabled' : ''}>Dismiss</button>
      </div>
    </li>`;
  }).join('')}</ul>` : '<p class="activity-empty">Nothing needs you</p>';
}

export function historyDaysHtml(days) {
  return [...days].sort().reverse().map(day =>
    `<option value="${esc(day)}">${esc(dayFormat.format(new Date(`${day}T00:00:00Z`)))}</option>`).join('');
}

export function historyHtml(rows, error = false) {
  if (error) return '<p class="activity-empty" role="status">This day could not be loaded.</p>';
  return rows === null ? `<p class="activity-empty" role="status">Loading history…</p>${loadingLines()}`
    : rows.length ? `<ul class="activity-list activity-log">${rows.map(row => {
      const title = resolveTitle(row);
      return `<li class="activity-row row" data-motion-row="event:${esc(row.id)}">
      <div class="activity-main"><h2 title="${esc(title.original)}">${esc(title.text)}</h2><p>${meta(row)}</p></div>
      <p class="activity-event ${row.kind === 'failed' ? 'tone-alert' : row.kind === 'waiting' ? 'tone-wait' : ''}">
        ${esc(eventLabels[row.kind] ?? row.kind)}
      </p>
      ${time(row.at)}
    </li>`;
    }).join('')}</ul>` : '<p class="activity-empty">No alerts recorded</p>';
}

export function connectionsHtml(checks) {
  return checks.length ? `<ul class="connection-list">
    ${checks.map(check => `<li>
      <div><b>${esc(check.name)}</b> <span class="${check.hint ? 'tone-wait' : ''}">${esc(check.status)}
        ${check.until ? `until ${time(check.until, at => resetFormat.format(new Date(at)))}` : ''}</span></div>
      ${check.hint ? `<p>${esc(check.hint)}</p>` : ''}
    </li>`).join('')}
  </ul>` : '<p class="connection-empty">Checking connections…</p>';
}
