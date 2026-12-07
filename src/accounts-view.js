import { esc } from './render.js';
import { loadingLines, replaceContent } from './motion.js';

const dateFormat = new Intl.DateTimeFormat('en-GB', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
const dateText = value => {
  const date = new Date(value);
  return value && Number.isFinite(+date)
    ? dateFormat.format(date) : '';
};
const accountsCache = 'agents.accounts.dashboard.v1';
const piCache = 'agents.accounts.pi.v1';

function readCache(key) {
  try {
    const data = JSON.parse(localStorage.getItem(key));
    return Number.isFinite(Date.parse(data?.checkedAt)) ? data : null;
  } catch { return null; }
}

function saveCache(key, data) {
  try {
    if (data) localStorage.setItem(key, JSON.stringify(data));
    else localStorage.removeItem(key);
  } catch {}
}

export function updateText(checkedAt, refreshing, now = Date.now()) {
  const checked = Date.parse(checkedAt);
  if (!Number.isFinite(checked)) return '';
  const minutes = Math.max(0, Math.floor((now - checked) / 60_000));
  const age = minutes < 1 ? 'just now' : minutes < 60 ? `${minutes} min ago`
    : minutes < 1440 ? `${Math.floor(minutes / 60)} hr ago` : dateText(checkedAt);
  return `Updated ${age}${refreshing ? ' · refreshing…' : ''}`;
}

export function slotName(value) {
  const name = value.trim().toUpperCase();
  return /^[A-Z0-9][A-Z0-9_-]{0,15}$/.test(name) ? name : null;
}

export function windowText(window, now = Date.now()) {
  if (!Number.isFinite(window?.used)) return 'Not reported';
  const reset = Date.parse(window.resetsAt);
  if (Number.isFinite(reset) && reset <= now) return 'Reset elapsed · awaiting report';
  const resetText = dateText(window.resetsAt);
  return `${Math.round(window.used)}% used${resetText ? ' · resets ' + resetText : ' · reset unknown'}`;
}

const statusTone = status => status === 'Ready' ? 'ready'
  : ['At limit', 'Sign in required', 'Subscription unavailable', 'Unavailable'].includes(status) ? 'blocked'
    : ['Busy', 'Cooling down', 'Signing in'].includes(status) ? 'waiting' : 'unknown';

function quotaHtml(label, window, now, stale, account) {
  const reported = Number.isFinite(window?.used) && Date.parse(window.resetsAt) > now;
  const used = reported ? Math.max(0, Math.min(100, window.used)) : 0;
  const tone = stale ? 'stale' : used >= 100 ? 'full' : used >= 90 ? 'high' : '';
  const text = windowText(window, now);
  const percent = Math.round(window?.used);
  const amount = text.startsWith(`${percent}%`)
    ? `<span class="num" data-metric="${esc(account)}:${label}" data-value="${percent}">${percent}</span>${esc(text.slice(String(percent).length))}`
    : esc(text);
  return `<div class="account-quota">
    <div><b>${label}</b><span>${amount}</span></div>
    <div class="account-meter ${reported ? tone : 'unknown'}" aria-hidden="true"><i style="width:${used}%"></i></div>
  </div>`;
}

function accountTitle(row) {
  return row.kind === 'codex' ? `Codex ${row.name}` : row.kind === 'cos' ? `CoS ${row.name}` : 'Claude';
}

function card(row, preferred, now, staleDashboard) {
  const isCodex = row.kind === 'codex';
  const isCos = row.kind === 'cos';
  const selected = isCodex && row.registered && row.name.toUpperCase() === preferred?.toUpperCase();
  const managementLocked = staleDashboard || row.active || row.changing;
  const notes = [
    row.shared && 'Default home',
    row.active && 'Worker running',
    row.stale && 'Last report is stale',
    row.asOf && `${row.live ? 'Live' : 'Last report'} ${dateText(row.asOf)}`,
    row.connection && row.connection !== row.status && row.connection,
    Number.isFinite(row.workers) && Number.isFinite(row.cap) && `${row.workers}/${row.cap} workers`,
  ].filter(Boolean);
  const until = [row.blockedUntil, row.cooldownUntil].filter(value => Date.parse(value) > now)
    .sort((a, b) => Date.parse(a) - Date.parse(b)).at(-1);
  const actions = isCodex && row.registered ? `
    <button type="button" class="btn" data-slot="${esc(row.name)}" data-account-action="prefer"${staleDashboard || selected || row.changing || row.loggedIn === false ? ' disabled' : ''}>${selected ? 'Preferred' : 'Prefer'}</button>
    <button type="button" class="btn" data-slot="${esc(row.name)}" data-account-action="replace"${managementLocked ? ' disabled' : ''}>${row.loggedIn ? 'Replace' : 'Sign in'}</button>
    <button type="button" class="btn" data-slot="${esc(row.name)}" data-account-action="remove"${managementLocked ? ' disabled' : ''}>Remove</button>`
    : isCos ? `<button type="button" class="btn" data-profile="${esc(row.name)}" data-account-action="cos">Open profile</button>` : '';
  const key = `${row.kind}:${row.name ?? ''}`;
  const identity = [row.email, row.plan && row.plan[0].toUpperCase()+row.plan.slice(1)].filter(Boolean).map(esc).join(' · ');
  return `<article class="account-card" data-motion-row="${esc(key)}">
    <div class="account-card-head">
      <h3>${esc(accountTitle(row))}</h3>
      <span class="account-state ${statusTone(row.status)}"><i></i>${esc(row.status ?? 'Unknown')}</span>
    </div>
    ${identity ? `<p class="account-meta account-identity" title="${identity}">${identity}</p>` : ''}
    ${notes.length ? `<p class="account-meta">${notes.map(esc).join(' · ')}</p>` : ''}
    ${isCos ? '<p class="account-meta">Usage percentages are not reported by CoS.</p>'
      : quotaHtml('5-hour', row.fiveHour, now, row.stale || (isCodex && !row.live), key) + quotaHtml('Weekly', row.week, now, row.stale || (isCodex && !row.live), key)}
    ${until ? `<p class="account-meta">Blocked until ${esc(dateText(until))}</p>` : ''}
    ${row.hint ? `<p class="account-meta">${esc(row.hint)}</p>` : ''}
    ${row.kind === 'claude' && row.status === 'Sign in required' ? '<p class="account-meta">Run <code>claude auth login</code> to sign in.</p>' : ''}
    ${actions ? `<div class="account-actions">${actions}</div>` : ''}
  </article>`;
}

function dashboardStale(data, now, error) {
  const checked = Date.parse(data?.checkedAt);
  return Boolean(error) || !Number.isFinite(checked) || checked > now || now - checked > 120000;
}

function statusAt(row, now) {
  const windows = [row.fiveHour, row.week].filter(Boolean);
  const expired = windows.some(win => Date.parse(win.resetsAt) <= now);
  const blocked = Date.parse(row.blockedUntil) > now || windows.some(win => win.used >= 100 && Date.parse(win.resetsAt) > now);
  if ((row.status === 'Ready' && expired) ||
      (row.status === 'At limit' && !blocked && (expired || Date.parse(row.blockedUntil) <= now)) ||
      (row.status === 'Cooling down' && Date.parse(row.cooldownUntil) <= now)) return 'Unknown';
  return row.status;
}

export function accountHtml(data, now = Date.now(), error = '') {
  const message = error ? `<p class="account-status tone-alert" role="status">${esc(error)}</p>` : '';
  if (!data) return message || `<p class="account-status" role="status">Checking local accounts…</p>
    <div class="account-grid" aria-hidden="true">${`<div class="account-card">${loadingLines()}</div>`.repeat(3)}</div>`;
  const stale = dashboardStale(data, now, error);
  const accounts = ['claude', 'codex', 'cos'].flatMap(kind => (data.accounts ?? []).filter(row => row.kind === kind));
  if (!accounts.length) return message + '<p class="activity-empty">No local accounts found.</p>';
  return message + `<div class="account-grid" aria-label="Local accounts">${accounts.map(row =>
    card(stale ? { ...row, live: false, stale: true, status: 'Unknown', connection: null } :
      { ...row, status: statusAt(row, now) }, data.preferred, now, stale)).join('')}</div>`;
}

export function piHtml(pi, error = '') {
  if (error) return `<p class="account-meta tone-alert">${esc(error)}</p>`;
  if (!pi?.host) return '<p class="account-meta">Configure the existing SSH destination to check the Pi.</p>';
  if (!pi.reachable) return '<p class="account-meta">SSH unavailable. Check the trusted host and the configured key.</p>';
  const labels = { ready: 'Signed in', signin: 'Sign in required', missing: 'CLI unavailable', unknown: 'Unknown' };
  return ['codex', 'claude'].map(provider => {
    const state = pi[provider] ?? 'unknown';
    return `<div class="account-pi-row"><span>${provider === 'codex' ? 'Codex' : 'Claude Code'}</span><span class="account-meta">${labels[state] ?? labels.unknown}</span>
      ${state === 'signin' ? `<button type="button" class="btn" data-pi-provider="${provider}">Sign in on Pi</button>` : ''}</div>`;
  }).join('');
}

export function connectAccounts(invoke) {
  const $ = id => document.getElementById(`account-${id}`);
  const list = $('list'), form = $('add'), field = $('name'), status = $('status'), confirm = $('confirm');
  const refresh = $('refresh'), automatic = $('auto');
  const piDetails = $('pi-details'), piForm = $('pi-config');
  let visible = false, loading = false, busy = false, pending = null, timer, started = false;
  const cachedAccounts = invoke && readCache(accountsCache);
  let data = Array.isArray(cachedAccounts?.accounts) ? cachedAccounts : null;
  let pi = invoke ? readCache(piCache) : null;
  let piLoading = false, piBusy = false, renderedAccounts, renderedPi;
  let loadError = '', piError = '';
  const loginDone = 'Login completed. Open the matching CoS profile to sign in there if needed.';

  function notice(message = '', error = false, target = status) {
    target.textContent = message;
    target.classList.toggle('tone-alert', error);
    target.hidden = !message;
  }
  function controls() {
    refresh.disabled = !invoke || loading || busy;
    field.disabled = !invoke || busy || loading;
    form.querySelector('button').disabled = !invoke || busy || loading;
    automatic.disabled = !invoke || busy || loading || !data?.preferred;
    for (const button of list.querySelectorAll('button')) {
      button.disabled = !invoke || busy || loading || button.dataset.locked === 'true';
    }
    $('confirm-yes').disabled = busy || loading || dashboardStale(data, Date.now(), loadError);
    $('confirm-no').disabled = busy;
    $('pi-edit').disabled = !invoke || piLoading || piBusy;
    for (const button of piForm.querySelectorAll('button')) button.disabled = !invoke || piLoading || piBusy;
    for (const button of piDetails.querySelectorAll('button')) button.disabled = !invoke || piLoading || piBusy || Boolean(piError);
  }
  function paint() {
    const now = Date.now();
    const html = accountHtml(data, now, loadError);
    if (renderedAccounts !== html) {
      const focused = list.contains(document.activeElement) ? document.activeElement.dataset : null;
      replaceContent(list, renderedAccounts = html);
      for (const button of list.querySelectorAll('button')) button.dataset.locked = String(button.disabled);
      if (focused && !loading && !busy) {
        [...list.querySelectorAll('button:enabled')].find(({ dataset }) =>
          dataset.accountAction === focused.accountAction && dataset.slot === focused.slot
          && dataset.profile === focused.profile)?.focus({ preventScroll: true });
      }
    }
    const preferredRow = data?.accounts?.find(row => row.kind === 'codex' && row.registered &&
      row.name.toUpperCase() === data.preferred?.toUpperCase());
    $('preference').textContent = data?.preferred
      ? preferredRow ? `Preferred when available: Codex ${preferredRow.name}` : 'Saved preference unavailable · automatic routing'
      : 'New tasks use automatic routing';
    $('checked').textContent = updateText(data?.checkedAt, loading, now);
    if (pending && !busy) {
      const row = data?.accounts?.find(row => row.kind === 'codex' && row.registered && row.name === pending.name);
      if (!row || row.active || row.changing || dashboardStale(data, now, loadError)) cancel();
    }
    controls();
  }
  async function load() {
    if (!invoke || loading || busy) return;
    loading = true;
    if (visible) paint();
    try {
      data = await invoke('accounts_dashboard');
      saveCache(accountsCache, data);
      loadError = '';
    } catch (error) {
      loadError = String(error);
    } finally {
      loading = false;
      if (visible) paint();
      else controls();
    }
  }
  async function loadPi() {
    if (!invoke || piLoading || piBusy) return;
    piLoading = true;
    if (visible) paintPi();
    try {
      pi = { ...await invoke('accounts_pi_status'), checkedAt: new Date().toISOString() };
      saveCache(piCache, pi);
      piError = '';
    }
    catch { piError = 'Pi status could not be checked. Refresh to try again.'; }
    finally {
      piLoading = false;
      if (visible) paintPi();
      else controls();
    }
  }
  function paintPi() {
    $('pi-state').textContent = pi?.host ? (pi.reachable ? 'Connected · ' : 'Offline · ') + pi.host
      : pi ? 'Not configured' : piError ? 'Unavailable' : 'Checking…';
    const checked = updateText(pi?.checkedAt, piLoading);
    $('pi-checked').textContent = checked && piError && !piLoading ? `${checked} · refresh failed` : checked;
    const html = pi || piError ? piHtml(pi, pi ? '' : piError) : '';
    if (renderedPi !== html) piDetails.innerHTML = renderedPi = html;
    controls();
  }
  function cancel() {
    pending = null;
    confirm.hidden = true;
  }
  function ask(operation, name) {
    pending = { operation, name };
    $('confirm-text').textContent = operation === 'remove'
      ? `Remove Codex ${name} from Orchestra routing? Its local login and transcripts stay on disk. If no slots remain, Orchestra may use the default Codex home.`
      : `Sign in to Codex ${name} in Chrome. Replacing the account archives the old session usage. Close any Codex sessions using this home first.`;
    $('confirm-yes').textContent = operation === 'remove' ? 'Remove slot' : 'Continue to login';
    confirm.hidden = false;
    $('confirm-yes').focus();
  }
  async function perform(command, args, message, done) {
    if (!invoke || busy || loading) return;
    busy = true;
    controls();
    notice(message);
    try {
      await invoke(command, args);
      if (args.operation === 'add') field.value = '';
      notice(done);
    } catch (error) {
      notice(String(error), true);
    } finally {
      busy = false;
      cancel();
      controls();
      load();
    }
  }
  form.addEventListener('submit', event => {
    event.preventDefault();
    const name = slotName(field.value);
    if (!name) return notice('Use 1–16 letters, numbers, - or _, starting with a letter or number.', true);
    if (data?.accounts?.some(row => row.kind === 'codex' && row.registered && row.name.toUpperCase() === name)) {
      return notice('That slot already exists. Use Replace or Sign in on its card.', true);
    }
    cancel();
    perform('accounts_manage', { operation: 'add', name }, 'Finish signing in in the Chrome window. Agents will refresh when it closes.', loginDone);
  });
  list.addEventListener('click', event => {
    const button = event.target.closest('[data-account-action]');
    if (!button || button.disabled || busy || !invoke) return;
    const { accountAction: operation, slot: name, profile } = button.dataset;
    if (operation === 'prefer') {
      cancel();
      perform('accounts_prefer', { name }, 'Saving preference…', 'Preferred slot saved.');
    } else if (operation === 'cos') {
      cancel();
      perform('accounts_open_cos', { name: profile }, 'Opening CoS…', 'Use Setup → Sign in to ChatGPT in that profile.');
    } else ask(operation, name);
  });
  $('confirm-yes').addEventListener('click', () => {
    if (!pending || $('confirm-yes').disabled) return;
    const { operation, name } = pending;
    perform('accounts_manage', { operation, name },
      operation === 'remove' ? 'Removing slot…' : 'Finish signing in in the Chrome window.',
      operation === 'remove' ? 'Slot removed from routing.' : loginDone);
  });
  $('confirm-no').addEventListener('click', cancel);
  automatic.addEventListener('click', () => {
    cancel();
    perform('accounts_prefer', { name: null }, 'Saving preference…', 'Automatic routing restored.');
  });
  $('pi-edit').addEventListener('click', () => {
    notice('', false, $('pi-notice'));
    $('pi-host').value = pi?.host ?? '';
    $('pi-config').hidden = false;
    $('pi-host').focus();
  });
  $('pi-cancel').addEventListener('click', () => { $('pi-config').hidden = true; });
  piForm.addEventListener('submit', async event => {
    event.preventDefault();
    if (!invoke || piLoading || piBusy) return;
    piBusy = true;
    controls();
    try {
      await invoke('accounts_pi_configure', { host: $('pi-host').value });
      pi = null;
      piError = '';
      saveCache(piCache, null);
      piForm.hidden = true;
      notice('SSH destination saved.', false, $('pi-notice'));
    } catch (error) { notice(String(error), true, $('pi-notice')); }
    finally { piBusy = false; controls(); loadPi(); }
  });
  piDetails.addEventListener('click', async event => {
    const provider = event.target.closest('[data-pi-provider]')?.dataset.piProvider;
    if (!provider || !pi?.host || !invoke || piLoading || piBusy || piError) return;
    piBusy = true;
    controls();
    try {
      await invoke('accounts_pi_login', { provider, host: pi.host });
      notice('Finish the provider login in the Pi terminal, then refresh.', false, $('pi-notice'));
    } catch (error) { notice(String(error), true, $('pi-notice')); }
    finally { piBusy = false; controls(); }
  });
  const refreshAll = () => { started = true; load(); loadPi(); };
  refresh.addEventListener('click', () => { notice(); refreshAll(); });
  document.addEventListener('visibilitychange', () => {
    if (visible && !document.hidden) refreshAll();
  });
  if (invoke) {
    const prefetch = () => { if (!started) refreshAll(); };
    if (typeof requestIdleCallback === 'function') requestIdleCallback(prefetch, { timeout: 1500 });
    else setTimeout(prefetch, 1000);
  }
  return open => {
    visible = open;
    clearInterval(timer);
    if (!open) { if (!busy) cancel(); return; }
    paint();
    paintPi();
    if (!invoke) { notice('Open Agents to manage local accounts.'); $('pi-edit').disabled = true; return; }
    refreshAll();
    timer = setInterval(() => { if (!document.hidden) refreshAll(); }, 60_000);
  };
}
