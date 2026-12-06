import { esc } from './render.js';

const dateFormat = new Intl.DateTimeFormat('en-GB', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
const dateText = value => {
  const date = new Date(value);
  return value && Number.isFinite(+date)
    ? dateFormat.format(date) : '';
};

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

function quotaHtml(label, window, now, stale) {
  const reported = Number.isFinite(window?.used) && Date.parse(window.resetsAt) > now;
  const used = reported ? Math.max(0, Math.min(100, window.used)) : 0;
  const tone = stale ? 'stale' : used >= 100 ? 'full' : used >= 90 ? 'high' : '';
  return `<div class="account-quota">
    <div><b>${label}</b><span>${esc(windowText(window, now))}</span></div>
    <div class="account-meter ${reported ? tone : 'unknown'}" aria-hidden="true"><i style="width:${used}%"></i></div>
  </div>`;
}

function accountTitle(row) {
  return row.kind === 'codex' ? `Codex ${row.name}` : row.kind === 'cos' ? `CoS ${row.name}` : 'Claude';
}

function card(row, preferred, now) {
  const isCodex = row.kind === 'codex';
  const isCos = row.kind === 'cos';
  const selected = isCodex && row.registered && row.name === preferred;
  const notes = [
    row.shared && 'Default home',
    row.active && 'Worker running',
    row.stale && 'Last report is stale',
    row.asOf && `${row.live ? 'Live' : 'Last report'} ${dateText(row.asOf)}`,
    row.connection && row.connection !== row.status && row.connection,
    Number.isFinite(row.workers) && Number.isFinite(row.cap) && `${row.workers}/${row.cap} workers`,
  ].filter(Boolean);
  const until = [row.blockedUntil, row.cooldownUntil].filter(value => Date.parse(value) > now).sort().at(-1);
  const actions = isCodex && row.registered ? `
    <button type="button" class="btn" data-slot="${esc(row.name)}" data-account-action="prefer"${selected || row.changing || row.loggedIn === false ? ' disabled' : ''}>${selected ? 'Preferred' : 'Prefer'}</button>
    <button type="button" class="btn" data-slot="${esc(row.name)}" data-account-action="replace"${row.active || row.changing ? ' disabled' : ''}>${row.loggedIn ? 'Replace' : 'Sign in'}</button>
    <button type="button" class="btn" data-slot="${esc(row.name)}" data-account-action="remove"${row.active || row.changing ? ' disabled' : ''}>Remove</button>`
    : isCos ? `<button type="button" class="btn" data-profile="${esc(row.name)}" data-account-action="cos">Open profile</button>` : '';
  return `<article class="account-card">
    <div class="account-card-head">
      <h3>${esc(accountTitle(row))}</h3>
      <span class="account-state ${statusTone(row.status)}"><i></i>${esc(row.status ?? 'Unknown')}</span>
    </div>
    ${row.email || row.plan ? `<p class="account-meta account-identity" title="${esc(row.email)}">${[row.email, row.plan && row.plan[0].toUpperCase()+row.plan.slice(1)].filter(Boolean).map(esc).join(' · ')}</p>` : ''}
    ${notes.length ? `<p class="account-meta">${notes.map(esc).join(' · ')}</p>` : ''}
    ${isCos ? '<p class="account-meta">Usage percentages are not reported by CoS.</p>'
      : quotaHtml('5-hour', row.fiveHour, now, row.stale || (isCodex && !row.live)) + quotaHtml('Weekly', row.week, now, row.stale || (isCodex && !row.live))}
    ${until ? `<p class="account-meta">Blocked until ${esc(dateText(until))}</p>` : ''}
    ${row.hint ? `<p class="account-meta">${esc(row.hint)}</p>` : ''}
    ${row.kind === 'claude' && row.status === 'Sign in required' ? '<p class="account-meta">Run <code>claude auth login</code> to sign in.</p>' : ''}
    ${actions ? `<div class="account-actions">${actions}</div>` : ''}
  </article>`;
}

export function accountHtml(data, now = Date.now()) {
  if (!data) return '<p class="activity-empty">Checking local accounts…</p>';
  const accounts = ['claude', 'codex', 'cos'].flatMap(kind => (data.accounts ?? []).filter(row => row.kind === kind));
  return `<div class="account-grid" aria-label="Local accounts">${accounts.map(row => card(row, data.preferred, now)).join('')}</div>`;
}

export function piHtml(pi) {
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
  let visible = false, data = null, loading = false, busy = false, pending = null, timer;
  let pi = null, piLoading = false, piBusy = false, renderedAccounts, renderedPi;

  function notice(message = '', error = false) {
    status.textContent = message;
    status.classList.toggle('tone-alert', error);
    status.hidden = !message;
  }
  function controls() {
    refresh.disabled = !invoke || loading || busy;
    field.disabled = !invoke || busy || loading;
    form.querySelector('button').disabled = !invoke || busy || loading;
    automatic.disabled = !invoke || busy || loading || !data?.preferred;
    for (const button of list.querySelectorAll('button')) {
      button.disabled = !invoke || busy || loading || button.dataset.locked === 'true';
    }
    $('confirm-yes').disabled = busy || loading;
    $('confirm-no').disabled = busy;
    $('pi-edit').disabled = !invoke || piLoading || piBusy;
    for (const button of piForm.querySelectorAll('button')) button.disabled = !invoke || piLoading || piBusy;
    for (const button of piDetails.querySelectorAll('button')) button.disabled = !invoke || piLoading || piBusy;
  }
  function paint() {
    const html = accountHtml(data);
    if (renderedAccounts !== html) {
      list.innerHTML = renderedAccounts = html;
      for (const button of list.querySelectorAll('button')) button.dataset.locked = String(button.disabled);
    }
    $('preference').textContent = data?.preferred ? `Preferred for new tasks: Codex ${data.preferred}` : 'New tasks use automatic routing';
    $('checked').textContent = data?.checkedAt ? `Checked ${dateText(data.checkedAt)}` : '';
    controls();
  }
  async function load() {
    if (!visible || !invoke || loading || busy) return;
    loading = true;
    controls();
    try {
      data = await invoke('accounts_dashboard');
      if (visible) paint();
    } catch (error) {
      if (data) data = { ...data, accounts: data.accounts.map(row => ({ ...row, live: false, stale: true, status: 'Unknown' })) };
      if (visible) {
        notice(String(error), true);
        paint();
      }
    } finally {
      loading = false;
      controls();
    }
  }
  async function loadPi() {
    if (!invoke || !visible || piLoading || piBusy) return;
    piLoading = true;
    controls();
    try { pi = await invoke('accounts_pi_status'); }
    catch { pi = { ...pi, reachable: false }; }
    finally { piLoading = false; controls(); }
    if (visible) paintPi();
  }
  function paintPi() {
    $('pi-state').textContent = pi?.host ? (pi.reachable ? 'Connected · ' : 'Offline · ') + pi.host : pi ? 'Not configured' : 'Checking…';
    const html = piHtml(pi);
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
    perform('accounts_manage', { operation: 'add', name }, 'Finish signing in in the Chrome window. Agents will refresh when it closes.', 'Login completed. Open the matching CoS profile to sign in there if needed.');
  });
  list.addEventListener('click', event => {
    const button = event.target.closest('[data-account-action]');
    if (!button || busy || !invoke) return;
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
    if (!pending) return;
    const { operation, name } = pending;
    perform('accounts_manage', { operation, name },
      operation === 'remove' ? 'Removing slot…' : 'Finish signing in in the Chrome window.',
      operation === 'remove' ? 'Slot removed from routing.' : 'Login completed. Open the matching CoS profile to sign in there if needed.');
  });
  $('confirm-no').addEventListener('click', cancel);
  automatic.addEventListener('click', () => {
    cancel();
    perform('accounts_prefer', { name: null }, 'Saving preference…', 'Automatic routing restored.');
  });
  $('pi-edit').addEventListener('click', () => {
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
      piForm.hidden = true;
    } catch (error) { notice(String(error), true); }
    finally { piBusy = false; controls(); loadPi(); }
  });
  piDetails.addEventListener('click', async event => {
    const provider = event.target.closest('[data-pi-provider]')?.dataset.piProvider;
    if (!provider || !pi?.host || !invoke || piLoading || piBusy) return;
    piBusy = true;
    controls();
    try {
      await invoke('accounts_pi_login', { provider, host: pi.host });
      notice('Finish the provider login in the Pi terminal, then refresh.');
    } catch (error) { notice(String(error), true); }
    finally { piBusy = false; controls(); }
  });
  const refreshAll = () => { load(); loadPi(); };
  refresh.addEventListener('click', () => { notice(); refreshAll(); });
  document.addEventListener('visibilitychange', () => {
    if (visible && !document.hidden) refreshAll();
  });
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
