import { historyDaysHtml } from './activity-view.js';
import { esc, originalTitleHtml } from './render.js';
import { enterView, loadingLines, replaceContent, replaceMarkup } from './motion.js';
import { resolveTitle } from './titles.js';

const providerName = provider => ({ chat: 'CoS', codex: 'Codex', claude: 'Claude', agy: 'Antigravity' })[provider] ?? provider;
const route = (provider, account) => [providerName(provider), account && (
  provider === 'chat' ? `Profile ${account}` : provider === 'codex' ? `Slot ${account}` : account
)].filter(Boolean);
const clock = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
const OUTCOME_KEY = 'agents.runs.outcome';
const receiptTitle = row => resolveTitle({
  ...row, titleInfo: { workerTitle: row.title, ...row.titleInfo },
}, 'Orchestra run');

function duration(seconds) {
  if (seconds == null) return 'Duration unavailable';
  const total = Math.round(seconds);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor(total / 60) % 60;
  if (hours) return `${hours} h ${minutes} min`;
  if (minutes) return `${minutes} min ${total % 60} s`;
  return `${total} s`;
}

export function receiptHtml(row, count = 1, expanded = false, groupId = row.id) {
  const title = receiptTitle(row);
  const folder = row.folder || row.project;
  const project = folder?.split(/[\\/]/u).filter(Boolean).at(-1);
  const outcome = ({
    0: 'Completed',
    124: 'Timed out',
    130: 'Interrupted',
    3: row.provider === 'chat' ? 'CoS unavailable' : 'No worker was free',
  })[row.exit] ?? `Failed (exit ${row.exit})`;
  const details = [...route(row.provider, row.account), row.model].filter(Boolean).map(esc).join(' · ');
  const changes = [
    row.switchedFrom.length && `Switched from ${row.switchedFrom.map(slot => `Slot ${slot}`).join(', ')}`,
    row.fallbackFrom && `Fallback from ${providerName(row.fallbackFrom)}`,
  ].filter(Boolean).map(esc).join(' · ');
  return `<li class="run-receipt row" data-motion-row="${esc(row.id)}"${folder ? ` title="${esc(folder)}"` : ''}>
    <div class="run-receipt-main">
      <div class="run-receipt-title">
        <h2 title="${esc(title.original)}">${esc(title.text)}</h2>
        ${count > 1 ? `<button class="btn run-repeat" type="button" data-repeat="${esc(groupId)}"
          aria-expanded="${expanded}" aria-label="${count} runs of ${esc(title.text)}">×${count}</button>` : ''}
      </div>
      ${project ? `<p class="run-folder">${esc(project)}</p>` : ''}
      <p>${details}</p>
      ${changes ? `<p class="tone-wait">${changes}</p>` : ''}
    </div>
    <div class="run-receipt-state">
      <span class="${row.exit === 0 ? 'run-ok' : [124, 130].includes(row.exit) ? 'tone-wait' : 'tone-alert'}"${row.exit === 3
        ? ` title="${row.provider === 'chat' ? 'CoS was off, not connected or at its ChatGPT limit' : 'Every Codex slot was full and no stand-in was available'}"` : ''}>${esc(outcome)}</span>
      <p><time datetime="${esc(row.endedAt)}">${esc(clock.format(new Date(row.endedAt)))}</time> · ${duration(row.durationSec)}</p>
    </div>
    <button class="btn" type="button" data-review="${esc(row.id)}" aria-label="Review ${esc(title.text)}">Review</button>
  </li>`;
}

function receiptGroupHtml(group, expanded) {
  const [newest, ...earlier] = group;
  const id = group.at(-1).id;
  const open = expanded.has(id);
  return receiptHtml(newest, group.length, open, id) + (open ? earlier.map(row => receiptHtml(row)).join('') : '');
}

export function reviewHtml({ summary, diff, diffError }, title = {}) {
  const files = diff?.files ?? [];
  return `${originalTitleHtml(title)}<section class="run-review-section">
    <h3>Worker summary</h3>
    <p class="run-summary ${summary ? '' : 'run-note'}">${summary ? esc(summary) : 'No saved summary for this run.'}</p>
  </section>
  <section class="run-review-section">
    <h3>Current project diff</h3>
    ${diff ? '<p class="run-note">Includes any other local changes in the project.</p>' : ''}
    ${files.map((file, index) => `<details class="run-file" data-file="${index}">
      <summary><span>${esc(file.name)}</span><small>${esc(file.kind)}</small></summary>
    </details>`).join('')}
    ${diff?.truncated ? '<p class="run-note">Some changes are outside the preview limit.</p>' : ''}
    ${!files.length && !diff?.truncated ? `<p class="run-note">${esc(diffError ?? (diff
      ? 'No local changes in this folder.' : 'No project folder is available for this receipt.'))}</p>` : ''}
  </section>`;
}

export function routingHtml(data) {
  const { runs, switches, fallbacks, groups } = data;
  const percent = runs ? new Intl.NumberFormat('en-US', { maximumFractionDigits: 1 }).format(fallbacks * 100 / runs) : '0';
  const peak = groups.reduce((max, row) => Math.max(max, row.medianSec ?? 0), 1);
  return `<div class="routing-numbers">
    <div><h2>Runs</h2><strong>${runs}</strong></div>
    <div><h2>Recorded slot switches</h2><strong>${switches}</strong></div>
    <div><h2>Fallbacks</h2><strong>${fallbacks}</strong><p>${fallbacks} of ${runs} runs · ${percent}%</p></div>
  </div>
  <section class="routing-times">
    <h2>Completion time</h2>
    <p class="run-note">Median elapsed time for successful runs, grouped by the final provider and account.</p>
    ${groups.length ? `<ul>${groups.map(row => `<li>
      <div><strong>${route(row.provider, row.account).map(esc).join(' · ')}</strong><p>${row.completed} completed</p></div>
      <div class="routing-time">
        ${row.medianSec == null ? '<span>No timed completions</span>' :
          `<progress aria-hidden="true" max="${peak}" value="${row.medianSec}"></progress><span class="num">${duration(row.medianSec)}</span>`}
      </div>
    </li>`).join('')}</ul>` : '<p class="run-note">No runs in this range.</p>'}
  </section>`;
}

export function connectRuns(invoke) {
  const $ = id => document.getElementById(id);
  const tabs = [...$('runs-tabs').querySelectorAll('button')];
  const list = $('run-list');
  const review = $('run-review');
  const content = $('run-review-content');
  const project = $('run-project');
  const day = $('run-day');
  const outcome = $('run-outcome');
  const range = $('routing-range');
  let visible = false, routing = false, request = 0;
  let selected, reviewData, groups = [], hasMore = false, limit = 50, listScroll = 0;
  const receipts = $('run-receipts'), routingResults = $('routing-results');
  const rendered = new WeakMap();
  const expanded = new Set();
  try {
    const saved = localStorage.getItem(OUTCOME_KEY);
    if (saved === 'failed' || saved === 'completed') outcome.value = saved;
  } catch {}

  function paint(container, html) {
    if (rendered.get(container) === html) return;
    replaceContent(container, html);
    rendered.set(container, html);
  }

  function renderRows() {
    const focusedRepeat = document.activeElement?.dataset.repeat;
    paint(receipts, groups.length
      ? `<ul class="run-receipts">${groups.map(group => receiptGroupHtml(group, expanded)).join('')}</ul>`
      : '<p class="activity-empty">No runs match these filters.</p>');
    if (focusedRepeat) {
      [...receipts.querySelectorAll('[data-repeat]')].find(button => button.dataset.repeat === focusedRepeat)
        ?.focus({ preventScroll: true });
    }
    $('run-more').hidden = !hasMore;
  }

  async function load() {
    if (!visible || selected) return;
    if (!invoke) {
      $('run-status').textContent = 'Open Agents to read local run history.';
      return;
    }
    const ticket = ++request;
    const destination = routing ? routingResults : receipts;
    if (!rendered.has(destination)) {
      $('run-status').textContent = 'Reading run history…';
      paint(destination, `<div class="run-loading">${loadingLines(4)}</div>`);
    }
    try {
      const data = await invoke('run_history', {
        project: project.value || null, day: routing ? null : day.value || null,
        outcome: routing ? null : outcome.value || null,
        range: routing ? range.value : null, limit,
      });
      if (ticket !== request || !visible || selected) return;
      const oldProject = project.value;
      const oldDay = day.value;
      project.innerHTML = '<option value="">All projects</option>' + data.projects
        .map(name => `<option value="${esc(name)}">${esc(name)}</option>`).join('');
      project.value = data.projects.includes(oldProject) ? oldProject : '';
      day.innerHTML = '<option value="">All days</option>' + historyDaysHtml(data.days);
      day.value = data.days.includes(oldDay) ? oldDay : '';
      if (project.value !== oldProject || (!routing && day.value !== oldDay)) return load();
      $('run-status').textContent = data.status ?? '';
      if (routing) paint(routingResults, routingHtml(data.routing));
      else {
        const active = document.activeElement;
        const focus = active === $('run-more') ? data.groups[groups.length]?.[0].id : active?.dataset.review;
        groups = data.groups;
        hasMore = data.hasMore;
        renderRows();
        if (focus) reviewButton(focus)?.focus({ preventScroll: true });
      }
    } catch (error) {
      if (ticket === request && visible && !selected) {
        $('run-status').textContent = String(error);
        if (destination.querySelector('.run-loading')) {
          destination.replaceChildren();
          rendered.delete(destination);
        }
      }
    }
  }

  const reviewButton = id => [...list.querySelectorAll('[data-review]')].find(button => button.dataset.review === id);

  function selectTab(next, resetScroll = true, refresh = true) {
    const lastId = selected?.id;
    selected = null;
    reviewData = null;
    content.replaceChildren();
    routing = next;
    review.hidden = true;
    list.hidden = false;
    $('run-heading').textContent = routing ? 'Routing review' : 'Run receipts';
    $('run-day-filter').hidden = routing;
    $('run-outcome-filter').hidden = routing;
    $('routing-range-filter').hidden = !routing;
    $('routing-results').hidden = !routing;
    $('run-receipts').hidden = routing;
    $('run-more').hidden = routing || !hasMore;
    tabs.forEach(button => button.setAttribute('aria-pressed', String((button.dataset.runs === 'routing') === routing)));
    if (resetScroll) $('runs').scrollTop = 0;
    else {
      $('runs').scrollTop = listScroll;
      reviewButton(lastId)?.focus({ preventScroll: true });
    }
    if (refresh) load();
  }

  async function openReview(id, entry) {
    const row = groups.flat().find(row => row.id === id) ?? entry;
    if (!row) return;
    if (routing) selectTab(false, true, false);
    selected = row;
    reviewData = null;
    const title = row.original ? { text: row.title, original: row.original } : receiptTitle(row);
    content.innerHTML = originalTitleHtml(title) + loadingLines(4);
    listScroll = $('runs').scrollTop;
    list.hidden = true;
    review.hidden = false;
    $('run-review-title').textContent = title.text;
    $('run-review-title').title = title.original;
    $('run-review-folder').textContent = row.folder || row.project;
    $('run-review-status').textContent = 'Reading project details…';
    $('runs').scrollTop = 0;
    $('run-back').focus({ preventScroll: true });
    try {
      const data = await invoke('run_review', { id });
      if (selected !== row) return;
      reviewData = data;
      const resolved = data.titleInfo ? receiptTitle({ ...row, titleInfo: data.titleInfo }) : title;
      $('run-review-title').textContent = resolved.text;
      $('run-review-title').title = resolved.original;
      replaceMarkup(content, reviewHtml(data, resolved));
      $('run-review-status').textContent = '';
    } catch (error) {
      if (selected === row) {
        $('run-review-status').textContent = String(error);
        replaceMarkup(content, originalTitleHtml(title));
      }
    }
  }

  tabs.forEach(button => button.addEventListener('click', event => {
    const next = button.dataset.runs === 'routing';
    const animate = next !== routing || selected;
    selectTab(next);
    if (animate) enterView(next ? routingResults : receipts, event?.detail > 0);
  }));
  $('run-back').addEventListener('click', () => selectTab(false, false));
  list.addEventListener('click', event => {
    const button = event.target.closest('[data-review]');
    if (button) openReview(button.dataset.review);
    const repeat = event.target.closest('[data-repeat]');
    if (repeat) {
      const id = repeat.dataset.repeat;
      if (expanded.has(id)) expanded.delete(id);
      else expanded.add(id);
      renderRows();
    }
  });
  content.addEventListener('toggle', event => {
    const details = event.target;
    if (!details.matches('[data-file][open]') || details.querySelector('pre')) return;
    const file = reviewData?.diff?.files[Number(details.dataset.file)];
    if (!file) return;
    const patch = document.createElement('pre');
    patch.textContent = file.patch;
    details.append(patch);
  }, true);
  $('run-more').addEventListener('click', () => {
    limit += 50;
    load();
  });
  for (const select of [project, day, outcome, range]) select.addEventListener('change', () => {
    if (select === outcome) {
      try { localStorage.setItem(OUTCOME_KEY, outcome.value); } catch {}
    }
    limit = 50;
    expanded.clear();
    load();
  });

  return {
    show(active) {
      visible = active;
      if (active) load();
      else request++;
    },
    refresh: load,
    open: openReview,
  };
}
