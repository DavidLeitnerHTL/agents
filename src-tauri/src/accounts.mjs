import fs from 'node:fs';
import path from 'node:path';
import { execFile } from 'node:child_process';
import { pathToFileURL } from 'node:url';

const date = value => typeof value === 'string' && Number.isFinite(Date.parse(value)) ? value : null;
const limit = value => Number.isFinite(value?.used) && value.used >= 0 && value.used <= 100
  ? { used: value.used, resetsAt: date(value.resetsAt) } : null;
const current = (value, now) => limit(value) && Date.parse(value.resetsAt) > +now;

export function readiness(usage, now, stale = false, live = false) {
  if (stale) return 'Unknown';
  const windows = [usage?.fiveHour, usage?.week];
  if (windows.some(value => current(value, now) && value.used >= 100)) return 'At limit';
  const reported = live ? windows.filter(Boolean) : windows;
  return reported.length && reported.every(value => current(value, now)) ? 'Ready' : 'Unknown';
}

function quota(usage) {
  return { fiveHour: limit(usage?.fiveHour), week: limit(usage?.week), asOf: date(usage?.asOf) };
}

export function codexRow(slot, { loggedIn, usage, blocked, shared, active = false, live = false, email, plan, changing = false }, now) {
  const until = date(blocked);
  return {
    kind: 'codex', name: slot.name, email: email ?? (typeof slot.email === 'string' ? slot.email : null),
    registered: !slot.primary, shared, active, loggedIn, blockedUntil: until, plan, changing,
    live,
    ...quota(usage?.fresh ? null : usage),
    status: changing ? 'Signing in' : loggedIn === false ? 'Sign in required' : Date.parse(until) > +now ? 'At limit' : loggedIn === true ? readiness(usage, now, !live, live) : 'Unknown',
  };
}

function readJson(filename) {
  try { return JSON.parse(fs.readFileSync(filename, 'utf8').replace(/^\uFEFF/, '')); }
  catch { return null; }
}

function homeKey(value) {
  try { value = fs.realpathSync.native(value); } catch { /* not created yet */ }
  value = path.resolve(value);
  return process.platform === 'win32' ? value.toLowerCase() : value;
}

function claudeAuth() {
  const exe = (process.env.PATH ?? '').split(path.delimiter)
    .map(dir => dir.replace(/^"|"$/g, ''))
    .filter(dir => path.isAbsolute(dir))
    .map(dir => path.join(dir, process.platform === 'win32' ? 'claude.exe' : 'claude'))
    .find(file => { try { return fs.statSync(file).isFile(); } catch { return false; } });
  if (!exe) return null;
  return new Promise(resolve => {
    execFile(exe, ['auth', 'status', '--json'], { timeout: 5000, windowsHide: true, encoding: 'utf8', maxBuffer: 65536 }, (_, stdout) => {
      try {
        const data = JSON.parse(stdout);
        resolve({ loggedIn: typeof data.loggedIn === 'boolean' ? data.loggedIn : null,
          email: typeof data.email === 'string' ? data.email : null });
      } catch { resolve(null); }
    });
  });
}

const reportAge = (budget, now) => +now - Date.parse(budget?.claude?.asOf ?? budget?.updatedAt);
const freshBudget = (budget, now) => budget?.stale !== true && reportAge(budget, now) >= 0 && reportAge(budget, now) <= 120000;

async function claudeRow(load, state, now) {
  const authPromise = claudeAuth();
  let budget = readJson(path.join(state, 'budget.json'));
  if (!freshBudget(budget, now)) {
    // Let Orchestra own the refresh, authentication and rate-limited cache writes.
    try { budget = await (await load('budget.mjs')).getBudget({ now }); } catch { /* Keep the last report. */ }
  }
  const auth = await authPromise;
  const claude = budget?.claude;
  const stale = !freshBudget(budget, new Date());
  return {
    kind: 'claude', name: 'Claude', email: auth?.email ?? null, loggedIn: auth?.loggedIn ?? null,
    ...quota(claude), asOf: date(claude?.asOf ?? budget?.updatedAt),
    stale, status: auth?.loggedIn === false ? 'Sign in required' : auth?.loggedIn === true ? readiness(claude, new Date(), stale) : 'Unknown',
  };
}

export async function collect(root, now = new Date()) {
  const load = name => import(pathToFileURL(path.join(root, 'lib', name)).href);
  const [
    { listSlots, defaultCodexHome, exhaustedUntil, sessionsDir, activeCodexSlots, loginInProgress },
    { probeAccount }, { readCodexUsage }, { stateDir }, { cosInstanceDetails },
  ] = await Promise.all(['codex-accounts.mjs', 'codex-rpc.mjs', 'codex-usage.mjs', 'paths.mjs', 'cos-instances.mjs'].map(load));
  const claude = claudeRow(load, stateDir(), now);
  const slots = listSlots();
  const mainHome = defaultCodexHome();
  const mainKey = homeKey(mainHome);
  if (!slots.some(slot => homeKey(slot.home) === mainKey)) {
    slots.push({ name: 'Default', home: mainHome, primary: true });
  }
  const accounts = [], probes = new Map();
  for (let i = 0; i < slots.length; i += 2) {
    const batch = await Promise.all(slots.slice(i, i + 2).map(async slot => {
      const key = homeKey(slot.home);
      const shared = key === mainKey;
      const name = slot.primary ? 'Codex' : slot.name;
      const changing = loginInProgress(slot);
      let probe = null;
      if (!changing && fs.existsSync(slot.home)) {
        if (!probes.has(key)) probes.set(key, probeAccount(slot.home).catch(() => null));
        probe = await probes.get(key);
      }
      const sameIdentity = !probe?.email || !slot.email || probe.email.toLowerCase() === slot.email.toLowerCase();
      const usage = probe?.usage ?? (probe?.loggedIn !== false && sameIdentity && !changing ? readCodexUsage(sessionsDir(slot)) : null);
      return codexRow(slot, { loggedIn: probe?.loggedIn ?? null, usage, shared, live: Boolean(probe?.usage),
        email: probe?.email, plan: probe?.plan, changing,
        blocked: sameIdentity ? exhaustedUntil(name, now) : null }, new Date());
    }));
    accounts.push(...batch);
  }
  const active = activeCodexSlots();
  for (const row of accounts) {
    row.active = active.has((row.registered ? row.name : 'Codex').toLowerCase()) || (row.shared && active.has('codex'));
  }
  accounts.unshift(await claude);
  for (const instance of cosInstanceDetails(now)) {
    accounts.push({
      kind: 'cos', name: instance.name, workers: instance.workers, cap: instance.cap,
      status: { off: 'Offline', ready: 'Unknown', exhausted: 'At limit', 'no-subscription': 'Subscription unavailable' }[instance.status] ?? 'Unknown',
      blockedUntil: date(instance.until), cooldownUntil: instance.cooldownUntil ? new Date(instance.cooldownUntil).toISOString() : null,
      processReady: instance.status === 'ready',
    });
  }
  return { accounts, checkedAt: new Date().toISOString() };
}

async function main(root) {
  // Only the explicit account DTO is written; never print source objects or subprocess output.
  console.log(JSON.stringify(await collect(root)));
}
