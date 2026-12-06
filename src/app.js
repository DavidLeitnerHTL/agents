import { viewModel, timeLabel, shiftTimes } from './model.js';
import { boardHtml, headerHtml, timelineHtml, inspectorHtml, COLORS } from './render.js';
import { enablePan } from './pan-view.js';
import { progressText, usageHtml } from './usage-view.js';
import { connectionsHtml, historyDaysHtml, historyHtml, needsHtml } from './activity-view.js';
import { needOccurrence, nextNeedsExpiry, parseDismissals, visibleNeeds } from './activity.js';
import { connectTasks } from './tasks-view.js';
import { connectRuns } from './runs-view.js';
import { connectProjects } from './projects-view.js';
import { connectAccounts } from './accounts-view.js';
import { enterView, loadingLines, motionAllowed, replaceContent, updateTimer } from './motion.js';

const tauri = window.__TAURI__;
const $ = id => document.getElementById(id);
const showTasks = connectTasks(tauri ? (command, args) => tauri.core.invoke(command, args) : null);
const runs = connectRuns(tauri ? (command, args) => tauri.core.invoke(command, args) : null);
const showAccounts = connectAccounts(tauri ? (command, args) => tauri.core.invoke(command, args) : null);
const projects = connectProjects(tauri ? (command, args) => tauri.core.invoke(command, args) : null, {
  live(node) {
    state.selected = node;
    state.error = null;
    setView('live');
  },
  review(id, title, folder) {
    setView('runs');
    runs.open(id, { id, title, folder });
  },
});
const exportButtons = [...$('usage-export').querySelectorAll('[data-export]')];
const viewSwitch = document.querySelector('.view-switch');
const viewButtons = [...viewSwitch.querySelectorAll('button')];
const preview = { static: new URLSearchParams(location.search).has('static') };
document.body.classList.toggle('static', preview.static);
const panView = enablePan($('viewport'), $('stage'), $('recenter'), () => !motionAllowed());
const state = {
  snapshot: null, range: 'hour', selected: null, error: null, wasStale: null,
  view: 'live', usageRange: '30d', usage: null,
  activity: null, activitySection: 'now', activityDay: null, activityEvents: null, activityDayError: false,
};
let boardKey, graph, inspectorKey, edgeMarkup, currentHeader, edgeFrame, hovered;
let usageRequest = 0;
let exportingUsage = false;
let activityRequest = 0;
let historyRequest = 0;
const pendingActions = new Set();
const openedNeeds = new Set();
const pendingNeeds = new Set();
const needErrors = new Map();
const DISMISS_KEY = 'agents.needs.dismissed.v1';
const dismissedNeeds = (() => {
  try { return parseDismissals(localStorage.getItem(DISMISS_KEY)); } catch { return new Map(); }
})();
let needExpiry = Infinity;
let activityMarkup;
const currentNeeds = () => visibleNeeds(state.activity?.needs ?? [], dismissedNeeds, Date.now());

const vmNow = () => viewModel(state.snapshot, Date.now(), state.range);

function render() {
  if (state.view !== 'live') return;
  const vm = vmNow();
  document.body.classList.toggle('is-stale', vm.stale);
  $('stale').hidden = !vm.stale;
  const header = headerHtml(vm);
  if (header !== currentHeader) replaceContent($('header'), currentHeader = header);
  $('timeline').innerHTML = timelineHtml(vm);
  state.wasStale = vm.stale;
  const nextBoard = JSON.stringify(vm.nodes, (key, value) => key === 'runs' ? undefined : value);
  if (vm.nodes && nextBoard !== boardKey) {
    boardKey = nextBoard;
    graph = vm;
    const focused = document.activeElement?.closest('.node')?.dataset.node;
    replaceContent($('cols'), boardHtml(vm));
    hovered = $('cols').querySelector('.node:hover')?.dataset.node;
    if (focused) $('cols').querySelector(`.node[data-node="${focused}"]`)?.focus({ preventScroll: true });
    scheduleEdges();
  }
  highlightGraph();
  renderInspector(vm);
}

function renderInspector(vm = vmNow()) {
  const panel = $('inspector');
  if (!vm.nodes || !Object.hasOwn(vm.nodes, state.selected)) {
    const focused = panel.contains(document.activeElement);
    panel.classList.remove('open');
    panel.inert = true;
    if (focused) {
      const node = [...$('cols').querySelectorAll('.node')].find(node => node.dataset.node === panel.dataset.node);
      (node ?? $('viewport')).focus({ preventScroll: true });
    }
    delete panel.dataset.node;
    inspectorKey = undefined;
    return;
  }
  const nextKey = JSON.stringify([vm.nodes[state.selected], state.error, vm.stale]);
  if (inspectorKey === nextKey) return;
  inspectorKey = nextKey;
  const focused = panel.contains(document.activeElement) ? document.activeElement.dataset : null;
  const scrollTop = panel.dataset.node === state.selected ? panel.querySelector('.scroll')?.scrollTop ?? 0 : 0;
  panel.classList.add('open');
  panel.inert = false;
  panel.dataset.node = state.selected;
  panel.innerHTML = inspectorHtml(vm, state.selected, state.error);
  const scroll = panel.querySelector('.scroll');
  if (scroll) scroll.scrollTop = scrollTop;
  updateActionButtons(panel, vm.stale);
  if (focused) {
    const button = [...panel.querySelectorAll('button:not(:disabled)')].find(({ dataset }) =>
      dataset.action === focused.action && dataset.id === focused.id && dataset.followUp === focused.followUp);
    (button ?? panel.querySelector('[data-close]'))?.focus({ preventScroll: true });
  }
}

const actionKey = ({ dataset }) => JSON.stringify([dataset.action, dataset.id]);

function updateActionButtons(panel, stale) {
  for (const button of panel.querySelectorAll('[data-action]')) {
    button.disabled = stale || pendingActions.has(actionKey(button));
  }
}

function port(key, side) {
  const node = document.querySelector(`.node[data-node="${key}"]`);
  // SVG coordinates stay in the board's layout space at every zoom.
  return [node.offsetLeft + (side === 'r' ? node.offsetWidth : 0), node.offsetTop + node.offsetHeight / 2];
}

function drawEdges() {
  if (state.view !== 'live' || !graph) return;
  const { edges, nodes } = graph;
  const svg = $('edges');
  const paths = edges.map(e => {
    const [x1, y1] = port(e.from, 'r'), [x2, y2] = port(e.to, 'l');
    const dx = Math.max(40, (x2 - x1) * .5);
    const color = COLORS[nodes[e.to].kind];
    const path = `d="M${x1} ${y1} C${x1 + dx} ${y1} ${x2 - dx} ${y2} ${x2} ${y2}" fill="none"${e.fallback ? ' stroke-dasharray="4 5"' : ''}`;
    return `<g data-from="${e.from}" data-to="${e.to}">
      <path ${path} stroke="${e.live ? color : '#3a3f46'}" stroke-opacity="${e.live ? .6 : 1}" stroke-width="1.4"/>
      <path class="edge-highlight" ${path} stroke="${color}" stroke-width="2"/>
    </g>`;
  });
  const markup = paths.join('');
  if (markup === edgeMarkup) return;
  svg.innerHTML = edgeMarkup = markup;
  highlightGraph();
}

function scheduleEdges() {
  if (edgeFrame !== undefined || state.view !== 'live') return;
  edgeFrame = requestAnimationFrame(() => {
    edgeFrame = undefined;
    drawEdges();
  });
}

function highlightGraph() {
  const focused = $('cols').querySelector('.node:focus-visible')?.dataset.node;
  const key = state.wasStale ? null : hovered ?? focused ?? state.selected;
  const connected = new Set();
  for (const edge of $('edges').children) {
    const { from, to } = edge.dataset;
    const related = key === from || key === to;
    edge.classList.toggle('is-related', related);
    edge.classList.toggle('is-muted', Boolean(key && !related));
    if (related) connected.add(key === from ? to : from);
  }
  for (const node of $('cols').querySelectorAll('.node')) {
    const selected = node.dataset.node === state.selected;
    node.classList.toggle('sel', selected);
    node.classList.toggle('is-related', connected.has(node.dataset.node));
    if (node.getAttribute('aria-pressed') !== String(selected)) node.setAttribute('aria-pressed', selected);
  }
}

function tick() {
  if (state.view === 'activity' && state.activitySection === 'now' && Date.now() >= needExpiry) renderActivity();
  if (state.view !== 'live') return;
  const now = Date.now();
  if (state.snapshot && (now - Date.parse(state.snapshot.updatedAt) > 45_000) !== state.wasStale) return render();
  for (const el of document.querySelectorAll('#cols [data-time], #inspector.open [data-time]')) {
    const t = timeLabel({ state: el.dataset.state, startedAt: el.dataset.start, lastToolAt: el.dataset.last || null }, now);
    if (el.textContent !== t.text) {
      updateTimer(el, t.text, !state.wasStale && /^\d/.test(t.text));
      el.className = `time tone-${t.tone}`;
    }
  }
}

function select(key, pointer = false) {
  state.selected = state.selected === key ? null : key;
  state.error = null;
  const panel = $('inspector');
  panel.classList.toggle('animate-inspector', pointer);
  highlightGraph();
  renderInspector();
  if (state.selected && !pointer) panel.querySelector('[data-close]')?.focus({ preventScroll: true });
}

async function runAction(button) {
  const key = actionKey(button);
  if (state.wasStale || pendingActions.has(key)) return;
  const panel = $('inspector');
  const node = state.selected;
  state.error = null;
  pendingActions.add(key);
  button.disabled = true;
  try {
    if (!tauri) throw 'Actions work in the app only';
    await tauri.core.invoke('action', { kind: button.dataset.action, id: button.dataset.id });
  } catch (error) {
    if (state.selected === node && [...panel.querySelectorAll('[data-action]')].some(item => actionKey(item) === key)) {
      state.error = String(error);
    }
  } finally {
    pendingActions.delete(key);
    updateActionButtons(panel, state.wasStale);
  }
  renderInspector();
}

$('cols').addEventListener('click', e => { const n = e.target.closest('.node'); if (n) select(n.dataset.node, e.detail > 0); });
$('cols').addEventListener('keydown', e => {
  const n = e.target.closest('.node');
  if (n && (e.key === 'Enter' || e.key === ' ')) {
    e.preventDefault();
    if (!e.repeat) select(n.dataset.node);
  }
});
for (const type of ['pointerover', 'pointerout']) $('cols').addEventListener(type, event => {
  if (event.pointerType === 'touch') return;
  const target = type === 'pointerover' ? event.target : event.relatedTarget;
  const key = target?.closest?.('.node')?.dataset.node;
  if (key === hovered) return;
  hovered = key;
  highlightGraph();
});
$('cols').addEventListener('focusin', highlightGraph);
$('cols').addEventListener('focusout', () => queueMicrotask(highlightGraph));
$('inspector').addEventListener('click', e => {
  if (e.target.closest('[data-close]')) return select(state.selected, e.detail > 0);
  const followUp = e.target.closest('[data-follow-up]');
  if (followUp) return setView('tasks', followUp.dataset.followUp);
  const b = e.target.closest('[data-action]');
  if (b) runAction(b);
});
addEventListener('keydown', e => { if (e.key === 'Escape' && state.view === 'live' && state.selected) select(state.selected); });
for (const b of $('live-range').querySelectorAll('button')) b.addEventListener('click', () => {
  state.range = b.dataset.range;
  for (const x of $('live-range').querySelectorAll('button')) x.setAttribute('aria-pressed', String(x === b));
  render();
});
new ResizeObserver(scheduleEdges).observe($('cols'));

function showUsageStatus(text, error = '') {
  const status = $('usage-status');
  if (status.textContent !== text) status.textContent = text;
  status.title = error;
}

function updateExportButtons() {
  for (const button of exportButtons) button.disabled = exportingUsage || !state.usage?.lastScan;
}

for (const button of exportButtons) button.addEventListener('click', async () => {
  exportingUsage = true;
  updateExportButtons();
  $('usage-export').open = false;
  $('usage-export').querySelector('summary').focus();
  try {
    const saved = await tauri.core.invoke('usage_export', { range: state.usageRange, format: button.dataset.export });
    if (saved && state.view === 'tokens') showUsageStatus('Usage export saved');
  } catch (error) {
    if (state.view === 'tokens') showUsageStatus(String(error));
  } finally {
    exportingUsage = false;
    updateExportButtons();
  }
});

async function loadUsage() {
  if (state.view !== 'tokens') return;
  if (!tauri) {
    showUsageStatus('Open Agents to read local usage.');
    return;
  }
  const request = ++usageRequest;
  try {
    const data = await tauri.core.invoke('usage_summary', { range: state.usageRange });
    if (request !== usageRequest || state.view !== 'tokens') return;
    state.usage = data;
    updateExportButtons();
    showUsageStatus(data.error ? 'Usage scan failed' : progressText(data.progress, !data.lastScan), data.error ?? '');
    const panel = $('tokens');
    const expanded = new Set([...panel.querySelectorAll('details[open]')].map(el => el.dataset.usageDetail));
    const scrollTop = panel.scrollTop;
    const oldChart = panel.querySelector('.usage-chart-scroll');
    const chartScroll = oldChart?.scrollLeft ?? 0;
    const focused = document.activeElement;
    const focusedDetail = focused?.closest('details')?.dataset.usageDetail;
    replaceContent($('usage-content'), usageHtml(data));
    for (const el of panel.querySelectorAll('details')) {
      el.open = expanded.has(el.dataset.usageDetail);
      if (el.dataset.usageDetail === focusedDetail) el.querySelector('summary').focus({ preventScroll: true });
    }
    panel.scrollTop = scrollTop;
    const chart = panel.querySelector('.usage-chart-scroll');
    if (chart) {
      chart.scrollLeft = chartScroll;
      if (oldChart && focused === oldChart) chart.focus({ preventScroll: true });
    }
  } catch (error) {
    if (request === usageRequest && state.view === 'tokens') {
      showUsageStatus('Usage is unavailable', String(error));
      if (!state.usage?.lastScan) $('usage-content').replaceChildren();
    }
  }
}

function renderActivity() {
  if (state.view !== 'activity') return;
  const history = state.activitySection === 'history';
  const title = history ? 'Alert history' : 'Needs You';
  const list = $('activity-list');
  if ($('activity-title').textContent !== title) {
    $('activity-title').textContent = title;
    $('activity').setAttribute('aria-label', title);
  }
  for (const b of $('activity-tabs').querySelectorAll('button')) {
    const pressed = String(b.dataset.activity === state.activitySection);
    if (b.getAttribute('aria-pressed') !== pressed) b.setAttribute('aria-pressed', pressed);
  }
  const notice = $('history-status');
  const hideNotice = !history || !state.activity?.historyError;
  if (notice.hidden !== hideNotice) notice.hidden = hideNotice;
  const message = hideNotice ? '' : 'Some local history could not be read or saved.';
  if (notice.textContent !== message) notice.textContent = message;
  const days = state.activity?.days ?? [];
  const pickerHidden = !history || !days.length;
  if ($('history-picker').hidden !== pickerHidden) $('history-picker').hidden = pickerHidden;
  let html;
  if (!state.activity) {
    html = `<p class="activity-empty" role="status">Checking activity…</p>${loadingLines()}`;
  } else if (history) {
    const picker = $('history-day');
    const key = days.join(',');
    if (picker.dataset.days !== key) {
      picker.innerHTML = historyDaysHtml(days);
      picker.dataset.days = key;
    }
    if (state.activityDay && picker.value !== state.activityDay) picker.value = state.activityDay;
    html = historyHtml(days.length ? state.activityEvents : [], state.activityDayError);
  } else {
    const rows = currentNeeds();
    needExpiry = nextNeedsExpiry(rows);
    html = needsHtml(rows, openedNeeds, needErrors, pendingNeeds);
  }
  // Connection or history updates often leave the visible rows unchanged.
  if (html === activityMarkup) return;
  const focused = document.activeElement;
  const focusKey = focused?.dataset.dismiss !== undefined ? 'dismiss' : 'need';
  const focusId = focused?.dataset[focusKey];
  const focusIndex = focusId ? [...list.querySelectorAll(`[data-${focusKey}]`)].indexOf(focused) : -1;
  replaceContent(list, activityMarkup = html);
  if (!history && state.activity && focusId) {
    const buttons = [...list.querySelectorAll(`[data-${focusKey}]`)];
    const target = buttons.find(b => b.dataset[focusKey] === focusId);
    (target ?? buttons[Math.max(0, Math.min(focusIndex, buttons.length - 1))]
      ?? $('activity-tabs').querySelector('[data-activity="now"]'))?.focus({ preventScroll: true });
  }
}

async function loadHistory() {
  if (!tauri || state.view !== 'activity' || state.activitySection !== 'history') return;
  const day = state.activityDay;
  if (!day) return;
  const request = ++historyRequest;
  try {
    const rows = await tauri.core.invoke('activity_day', { day });
    if (request !== historyRequest || state.activityDay !== day) return;
    state.activityEvents = rows;
    state.activityDayError = false;
    renderActivity();
  } catch {
    if (request !== historyRequest || state.activityDay !== day) return;
    state.activityEvents = [];
    state.activityDayError = true;
    renderActivity();
  }
}

async function loadActivity() {
  const request = ++activityRequest;
  let data;
  try {
    data = await tauri.core.invoke('activity_dashboard');
  } catch {
    if (request !== activityRequest) return;
    data = { needs: [], days: [], checks: [{ name: 'Agents', status: 'Activity unavailable', hint: 'Reopen Agents.' }], historyError: true };
  }
  if (request !== activityRequest || !data) return;
  const previous = state.activity;
  state.activity = data;
  const available = new Set(data.needs.map(row => row.id));
  for (const id of openedNeeds) if (!available.has(id)) openedNeeds.delete(id);
  for (const id of needErrors.keys()) if (!available.has(id)) needErrors.delete(id);
  const problems = data.checks.filter(row => row.hint).length;
  $('connection-count').textContent = problems || '';
  $('connections').dataset.status = problems ? 'problem' : data.checks.length ? 'ok' : '';
  $('connection-panel').innerHTML = connectionsHtml(data.checks);
  const followLatest = !state.activityDay || state.activityDay === previous?.days[0];
  if (followLatest || !data.days.includes(state.activityDay)) {
    const day = data.days[0] ?? null;
    if (state.activityDay !== day) {
      state.activityEvents = null;
      state.activityDayError = false;
    }
    state.activityDay = day;
  }
  renderActivity();
  if (state.activityEvents === null || previous?.historyRevision !== data.historyRevision) loadHistory();
}

async function openNeed(id) {
  const row = currentNeeds().find(row => row.id === id);
  if (!row || pendingNeeds.has(id)) return;
  if (row.action === 'details') {
    if (!openedNeeds.delete(id)) openedNeeds.add(id);
    renderActivity();
    return;
  }
  pendingNeeds.add(id);
  needErrors.delete(id);
  renderActivity();
  try {
    if (!tauri) throw 'Actions work in the app only.';
    await tauri.core.invoke('activity_open', { id });
  } catch (error) {
    needErrors.set(id, String(error));
  } finally {
    pendingNeeds.delete(id);
    renderActivity();
  }
}

function dismissNeed(id) {
  const row = currentNeeds().find(row => row.id === id);
  if (!row || pendingNeeds.has(id)) return;
  dismissedNeeds.set(id, needOccurrence(row));
  try { localStorage.setItem(DISMISS_KEY, JSON.stringify([...dismissedNeeds])); } catch {}
  openedNeeds.delete(id);
  needErrors.delete(id);
  renderActivity();
}

function placeIndicator(pointer = false) {
  const active = viewButtons.find(button => button.getAttribute('aria-pressed') === 'true');
  if (!active) return;
  viewSwitch.classList.toggle('glide-indicator', pointer);
  viewSwitch.style.setProperty('--indicator-x', `${active.offsetLeft + active.offsetWidth / 2}px`);
}

new ResizeObserver(() => placeIndicator()).observe(viewSwitch);

function setView(view, workerId, pointer = false) {
  const previous = state.view;
  state.view = ['tokens', 'activity', 'tasks', 'runs', 'projects', 'accounts'].includes(view) ? view : 'live';
  const switching = previous !== state.view;
  const tokens = state.view === 'tokens';
  const activity = state.view === 'activity';
  const tasks = state.view === 'tasks';
  const reviewingRuns = state.view === 'runs';
  const projectDesk = state.view === 'projects';
  const accounts = state.view === 'accounts';
  const live = state.view === 'live';
  if (!live) {
    hovered = undefined;
    panView.setActive(false);
  }
  try { localStorage.setItem('agents.view', state.view); } catch {}
  for (const b of viewButtons) b.setAttribute('aria-pressed', String(b.dataset.view === state.view));
  if (switching || !viewSwitch.style.getPropertyValue('--indicator-x')) placeIndicator(pointer && switching);
  for (const id of ['header', 'live']) $(id).hidden = !live;
  for (const id of ['usage-status', 'usage-range', 'usage-export', 'tokens']) $(id).hidden = !tokens;
  if (!tokens) $('usage-export').open = false;
  for (const id of ['activity-tabs', 'activity']) $(id).hidden = !activity;
  $('tasks').hidden = !tasks;
  for (const id of ['runs-tabs', 'runs']) $(id).hidden = !reviewingRuns;
  for (const id of ['project-tabs', 'projects']) $(id).hidden = !projectDesk;
  $('accounts').hidden = !accounts;
  showTasks(tasks, workerId);
  runs.show(reviewingRuns);
  projects.show(projectDesk);
  showAccounts(accounts);
  if (tokens) {
    if (!state.usage && tauri) {
      showUsageStatus(progressText(null, true));
      $('usage-content').innerHTML = usageHtml(null);
    }
    loadUsage();
  } else if (activity) {
    renderActivity();
    loadHistory();
  } else if (live) {
    render();
    panView.setActive(true);
  }
  if (switching) {
    enterView($(previous), false);
    enterView($(state.view), pointer);
  }
}

for (const b of viewButtons) b.addEventListener('click', event => setView(b.dataset.view, undefined, event.detail > 0));
for (const b of $('activity-tabs').querySelectorAll('button')) b.addEventListener('click', event => {
  const switching = state.activitySection !== b.dataset.activity;
  state.activitySection = b.dataset.activity;
  $('activity').scrollTop = 0;
  renderActivity();
  loadHistory();
  if (switching) enterView($('activity-list'), event.detail > 0);
});
$('activity-list').addEventListener('click', event => {
  const dismiss = event.target.closest('[data-dismiss]');
  if (dismiss) return dismissNeed(dismiss.dataset.dismiss);
  const button = event.target.closest('[data-need]');
  if (button) openNeed(button.dataset.need);
});
$('history-day').addEventListener('change', event => {
  state.activityDay = event.target.value;
  state.activityEvents = null;
  state.activityDayError = false;
  $('activity').scrollTop = 0;
  renderActivity();
  loadHistory();
});
for (const disclosure of [$('connections'), $('usage-export')]) {
  document.addEventListener('click', event => {
    if (!disclosure.contains(event.target)) disclosure.open = false;
  });
  disclosure.addEventListener('keydown', event => {
    if (event.key === 'Escape' && disclosure.open) {
      event.stopPropagation();
      disclosure.open = false;
      disclosure.querySelector('summary').focus();
    }
  });
}
for (const b of $('usage-range').querySelectorAll('button')) b.addEventListener('click', () => {
  state.usageRange = b.dataset.range;
  for (const x of $('usage-range').querySelectorAll('button')) x.setAttribute('aria-pressed', String(x === b));
  loadUsage();
});

async function start() {
  if (tauri) {
    state.snapshot = await tauri.core.invoke('get_snapshot');
    await tauri.event.listen('snapshot', event => { state.snapshot = event.payload; render(); });
    await tauri.event.listen('usage-scan-progress', event => {
      if (state.view === 'tokens') showUsageStatus(progressText(event.payload, !state.usage?.lastScan));
    });
    await tauri.event.listen('usage-scan-finished', () => loadUsage());
    await tauri.event.listen('activity-changed', loadActivity);
    await tauri.event.listen('runs-changed', runs.refresh);
    await tauri.event.listen('projects-changed', event => projects.refresh(event.payload));
    loadActivity();
  } else {
    // Browser preview: index.html?fixture=busy, times moved to now.
    const name = new URLSearchParams(location.search).get('fixture') ?? 'busy';
    const raw = await (await fetch(`fixtures/${name}.json`)).json();
    state.snapshot = shiftTimes(raw, Date.now());
    state.activity = { days: [], checks: [], needs: (state.snapshot.claude ?? []).filter(session => session.state === 'wait')
      .map(session => ({ ...session, at: session.lastToolAt ?? session.startedAt, source: 'Claude',
        occurrence: `fixture:${name}:${session.id}`, active: true, reason: 'Waiting for input or permission', action: 'focus' })) };
    $('connection-panel').textContent = 'Connections are checked in the app.';
    const sel = new URLSearchParams(location.search).get('sel');
    if (sel) state.selected = sel;
  }
  let savedView;
  try { savedView = localStorage.getItem('agents.view'); } catch {}
  setView(savedView);
  tauri?.window.getCurrentWindow().show();
  setInterval(tick, 1000);
  setInterval(render, 30_000);
}
start();
