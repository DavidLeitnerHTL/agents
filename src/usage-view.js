import { COLORS, esc, glyph } from './render.js';
import { compactTokens, dailySeries, exactTokens, rankUsage, splitUsage } from './usage.js';
import { loadingLines } from './motion.js';

const DATE = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric', year: 'numeric', timeZone: 'UTC' });
const AXIS_DATE = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric', timeZone: 'UTC' });
const dayLabel = (day, format = DATE) => format.format(new Date(`${day}T00:00:00Z`));
const amount = (number, estimate = false, key) => `<span class="num" title="${exactTokens(number)} tokens${estimate ? ' (estimate)' : ''}"${key
  ? ` data-metric="${key}" data-value="${number}" data-format="tokens"` : ''}>${compactTokens(number)}</span>`;
const estimates = { cosTool: 'Estimated tool-session usage', cosVisible: 'Visible text estimate' };
const rangeLabels = { today: 'Today', '7d': 'Last 7 days', '30d': 'Last 30 days', all: 'All time' };
const sum = rows => rows.reduce((total, row) => total + row.total, 0);
const rangeTotals = rows => [
  sum(rows.filter(row => !row.estimate)),
  sum(rows.filter(row => row.estimate)),
];
const KIND_CLASS = {
  Input: 'input', 'Cache read': 'read', 'Cache write': 'write', Output: 'output', Reasoning: 'reasoning',
  'Estimated tool-session usage': 'tool', 'Visible text estimate': 'visible',
};

export function progressText(progress, firstScan) {
  if (!progress) return firstScan ? 'Reading history…' : '';
  if (progress.finishing) return firstScan ? 'Finishing history scan…' : 'Finishing usage scan…';
  const label = firstScan ? 'Reading history…' : 'Updating usage…';
  const percent = progress.bytesTotal ? Math.min(99, Math.floor(100 * progress.bytesRead / progress.bytesTotal)) : null;
  return percent === null ? label : `${label} ${percent}%`;
}

function provider(kind, data) {
  const name = { claude: 'Claude', codex: 'Codex', cos: 'CoS' }[kind];
  const rows = data.providers.filter(row => row.provider === kind);
  const estimated = kind === 'cos';
  const total = sum(rows);
  const split = estimated ? rows.map(row => [estimates[row.source], row.total]).filter(([, value]) => value > 0) : splitUsage(rows[0] ?? {});
  const accounts = Map.groupBy(data.accounts.filter(row => row.provider === kind && row.account), row => row.account);
  const details = split.map(([label, count]) => `<span class="usage-kind"><i class="${KIND_CLASS[label]}"></i>${label} ${amount(count, estimated)}</span>`).join('');
  const bars = split.map(([label, count]) => `<i class="${KIND_CLASS[label]}" style="flex-grow:${count}" title="${label} · ${exactTokens(count)} tokens"></i>`).join('');
  return `<article class="usage-provider" style="--provider:${COLORS[kind]}">
    <div class="usage-provider-head"><h3>${glyph[kind](COLORS[kind])}${name}${estimated ? '<small>estimate</small>' : ''}</h3>
      <strong>${amount(total, estimated, `provider:${kind}`)}</strong></div>
    <div class="usage-stack" aria-hidden="true">${bars}</div><div class="usage-kinds">${details}</div>
    ${accounts.size ? `<div class="usage-accounts">${[...accounts].sort().map(([account, rows]) =>
      `<span>${estimated ? 'Profile' : 'Slot'} ${esc(account)} ${amount(sum(rows), estimated)}${estimated ? ' <small>estimate</small>' : ''}</span>`).join('')}</div>` : ''}
    ${kind === 'claude' ? claudeNote(data.claudeHistory) : ''}
  </article>`;
}

// Claude Code deletes transcripts after 30 days and its /usage counts every part of a reply.
function claudeNote(history) {
  if (!history?.claudeCodeTotal) return '';
  const restored = history.restored ? `Includes ${amount(history.restored)} restored for deleted transcripts · ` : '';
  return `<p class="usage-note" title="Claude Code writes one transcript line per part of a reply (thinking, text, tool call), each with the full token count, and /usage adds them all up. Agents counts each reply once. Days whose transcripts Claude Code deleted are restored from its daily totals at the measured ratio.">
    ${restored}Claude Code /usage shows ${amount(history.claudeCodeTotal)} because it counts each part of a reply</p>`;
}

function chart(data) {
  const days = dailySeries(data.days, data.from, data.to);
  const records = days.map(row => row.claude + row.codex);
  const estimatesByDay = days.map(row => row.estimate);
  const peak = values => values.reduce((highest, value) => Math.max(highest, value), 1);
  const recordedPeak = peak(records), estimatedPeak = peak(estimatesByDay);
  const [total, estimate] = rangeTotals(data.providers);
  const height = (value, max) => `${(value * 100 / max).toFixed(3)}%`;
  const recorded = days.map(row => `<div class="usage-day" title="${dayLabel(row.day)} · Claude ${exactTokens(row.claude)} · Codex ${exactTokens(row.codex)}">
    <i class="claude" style="height:${height(row.claude, recordedPeak)}"></i><i class="codex" style="height:${height(row.codex, recordedPeak)}"></i>
  </div>`).join('');
  const estimated = days.map(row => `<div class="usage-day" title="${dayLabel(row.day)} · ${exactTokens(row.estimate)} tokens (estimate)"><i class="cos" style="height:${height(row.estimate, estimatedPeak)}"></i></div>`).join('');
  const last = days.at(-1)?.day;
  const mid = days[Math.floor(days.length / 2)]?.day;
  return `<section class="usage-chart" style="--claude:${COLORS.claude};--codex:${COLORS.codex};--cos:${COLORS.cos}" aria-labelledby="usage-daily">
    <h2 id="usage-daily">Daily tokens</h2>
    <div class="usage-chart-scroll" tabindex="0" aria-label="Daily usage bars, scroll for earlier days">
      <div class="usage-chart-inner" style="--days:${days.length}">
        <div class="usage-chart-label"><span>Recorded <i class="claude"></i> Claude <i class="codex"></i> Codex</span>${amount(total, false, 'chart:recorded')}</div>
        <div class="usage-plot" role="img" aria-label="Daily recorded tokens, peak ${exactTokens(Math.max(0, ...records))}">${recorded}</div>
        <div class="usage-chart-label"><span><i class="cos"></i> CoS estimate</span>${amount(estimate, true, 'chart:estimate')}</div>
        <div class="usage-plot estimate" role="img" aria-label="Daily CoS token estimate, peak ${exactTokens(Math.max(0, ...estimatesByDay))}">${estimated}</div>
        <div class="usage-axis"><time>${dayLabel(data.from, AXIS_DATE)}</time>
          ${days.length > 4 ? `<time>${dayLabel(mid, AXIS_DATE)}</time>` : ''}
          ${days.length > 1 ? `<time>${dayLabel(last, AXIS_DATE)}</time>` : ''}</div>
      </div>
    </div>
  </section>`;
}

function ranking(title, rows, dimension) {
  const entries = rankUsage(rows, dimension);
  const shown = 5;
  const rowsHtml = items => items.map(row => `<li><span title="${esc(row.label)}">${esc(row.label)}</span>
    <span>${amount(row.total, row.estimate)}${row.estimate ? ' <small>estimate</small>' : ''}</span></li>`).join('');
  return `<section class="usage-ranking" aria-label="${title}">
    <h2>${title}</h2>
    ${entries.length ? `<ul>${rowsHtml(entries.slice(0, shown))}</ul>` : '<p class="usage-empty">No activity for this range.</p>'}
    ${entries.length > shown ? `<details data-usage-detail="${dimension}"><summary>Show ${entries.length - shown} more</summary><ul>${rowsHtml(entries.slice(shown))}</ul></details>` : ''}
  </section>`;
}

function coverage(data) {
  return `<footer class="usage-coverage"><details data-usage-detail="coverage"><summary>Source coverage</summary>
    <ul>${data.coverage.map(row => {
      const source = row.source === 'claude' ? 'Claude' : row.source === 'codex'
        ? (row.account ? `Codex · Slot ${row.account}` : 'Codex')
        : `CoS · Profile ${row.account} · ${estimates[row.source]}`;
      const range = row.first === row.last ? dayLabel(row.first) : `${dayLabel(row.first)} – ${dayLabel(row.last)}`;
      return `<li><span>${esc(source)}</span><span>${range}</span></li>`;
    }).join('') || '<li>Waiting for local usage records.</li>'}</ul>
    ${data.lastScan ? `<p>Last scan ${new Date(data.lastScan).toLocaleString('en-US')}</p>` : ''}
    ${data.unreadable ? `<p>Sources or files awaiting a read retry · ${data.unreadable}</p>` : ''}
    ${data.unresolvedLineage ? `<p>Codex rollouts awaiting parent history · ${data.unresolvedLineage}</p>` : ''}
  </details></footer>`;
}

export function usageHtml(data) {
  if (!data?.lastScan) return data?.error ? '' : `<div class="usage-hero">${loadingLines(2)}</div>
    <div class="usage-overview" aria-hidden="true">${loadingLines(4)}${loadingLines(3)}</div>`;
  const label = rangeLabels[data.range];
  const [recorded, estimate] = rangeTotals(data.providers);
  return `<section class="usage-hero" aria-label="Usage for the selected range">
      <div><strong>${amount(recorded, false, 'range:recorded')}</strong><p>${label}</p>
        <p class="usage-all-time">${data.range === 'all' ? '' : `All time ${amount(data.recordedAllTime)}`}${data.recordedSince
          ? `${data.range === 'all' ? 'Since' : ' since'} ${dayLabel(data.recordedSince, AXIS_DATE)}` : ''}</p></div>
      <div class="usage-estimate"><h2>CoS estimate</h2><strong>${amount(estimate, true, 'range:estimate')}</strong><p>${label}</p></div>
    </section>
    <div class="usage-overview"><div class="usage-providers"><h2>By provider</h2>
      ${['claude', 'codex', 'cos'].map(kind => provider(kind, data)).join('')}</div>${chart(data)}</div>
    <div class="usage-lists">${ranking('Models', data.models, 'model')}${ranking('Projects', data.projects, 'project')}</div>
    ${coverage(data)}`;
}
