import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { randomUUID } from 'node:crypto';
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

// Historical fallback only: do not read entire multi-megabyte transcripts on every refresh.
export function readRecentCodexUsage(directory, maxBytes = 1024 * 1024) {
  const dirs = [directory], files = [];
  while (dirs.length) {
    const dir = dirs.pop();
    let entries;
    try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch { continue; }
    for (const entry of entries) {
      const file = path.join(dir, entry.name);
      if (entry.isDirectory()) dirs.push(file);
      else if (entry.isFile() && /^rollout-.*\.jsonl$/.test(entry.name)) {
        try {
          const modified = fs.statSync(file).mtimeMs;
          if (files.length === 10 && modified <= files.at(-1).modified) continue;
          files.push({ file, modified });
          files.sort((a, b) => b.modified - a.modified);
          if (files.length > 10) files.pop();
        } catch { /* The transcript may have disappeared. */ }
      }
    }
  }
  const historicalWindow = value => {
    const reset = new Date(value?.resets_at * 1000);
    return Number.isFinite(value?.resets_at) && Number.isFinite(+reset)
      ? limit({ used: value.used_percent, resetsAt: reset.toISOString() }) : null;
  };
  if (!files.length) return null;
  const buffer = Buffer.allocUnsafe(maxBytes + 1);
  const marker = Buffer.from('"rate_limits"');
  let latest = null, latestTime = -Infinity;
  for (const { file } of files) {
    let fd;
    try {
      fd = fs.openSync(file, 'r');
      const size = fs.fstatSync(fd).size;
      const start = Math.max(0, size - maxBytes);
      const offset = start ? start - 1 : 0;
      const length = fs.readSync(fd, buffer, 0, size - offset, offset);
      const bytes = buffer.subarray(0, length);
      // Include the preceding byte to distinguish a complete first line from a truncated one.
      const boundary = start ? bytes.indexOf(10) : -1;
      if (start && boundary < 0) continue;
      const first = boundary + 1;
      // Search bytes backwards and decode only candidate JSON lines, once per line.
      for (let end = length; end > first;) {
        const found = bytes.lastIndexOf(marker, end - 1);
        if (found < first) break;
        const lineStart = bytes.lastIndexOf(10, found) + 1;
        const lineEnd = bytes.indexOf(10, found);
        end = lineStart;
        try {
          const entry = JSON.parse(bytes.toString('utf8', lineStart, lineEnd < 0 ? length : lineEnd));
          const time = typeof entry.timestamp === 'string' ? Date.parse(entry.timestamp) : NaN;
          if (!(time > latestTime)) continue;
          const limits = entry.payload?.rate_limits;
          const fiveHour = historicalWindow(limits?.primary), week = historicalWindow(limits?.secondary);
          if (fiveHour || week) {
            latest = { fiveHour, week, asOf: entry.timestamp };
            latestTime = time;
          }
        } catch { /* Ignore incomplete or malformed records. */ }
      }
    } catch { /* A transcript can disappear or be locked while scanning. */ }
    finally { if (fd !== undefined) fs.closeSync(fd); }
  }
  return latest;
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
        const defaultConfig = path.join(os.homedir(), '.claude');
        const config = typeof data.configDirectory === 'string' ? data.configDirectory : process.env.CLAUDE_CONFIG_DIR || defaultConfig;
        resolve({ loggedIn: typeof data.loggedIn === 'boolean' ? data.loggedIn : null,
          email: typeof data.email === 'string' ? data.email : null,
          defaultOAuth: data.authMethod === 'claude.ai' && homeKey(config) === homeKey(defaultConfig) });
      } catch { resolve(null); }
    });
  });
}

const reportAge = (budget, now) => +now - Date.parse(budget?.claude?.asOf ?? budget?.updatedAt);
const freshBudget = (budget, now) => budget?.stale !== true && reportAge(budget, now) >= 0 && reportAge(budget, now) <= 120000;

function writeCache(filename, value) {
  const temp = filename + '.' + randomUUID() + '.tmp';
  try {
    fs.mkdirSync(path.dirname(filename), { recursive: true });
    fs.writeFileSync(temp, JSON.stringify(value), { flag: 'wx' });
    fs.renameSync(temp, filename);
    return true;
  } catch { return false; }
  finally { try { fs.rmSync(temp, { force: true }); } catch { /* Already renamed. */ } }
}

export async function claudeBudget(state, cacheFile, now, fetchUsage, notBefore = 0) {
  const source = readJson(path.join(state, 'budget.json'));
  const local = cacheFile ? readJson(cacheFile) : null;
  const reports = [source, local].filter(budget => budget?.claude && reportAge(budget, now) >= 0
    && Date.parse(budget.claude.asOf ?? budget.updatedAt) >= notBefore
    && (limit(budget.claude.fiveHour) || limit(budget.claude.week)));
  const latest = reports.sort((a, b) => reportAge(a, now) - reportAge(b, now))[0] ?? null;
  if (freshBudget(latest, now)) return latest;
  const recent = [source?.updatedAt, local?.attemptedAt, readJson(path.join(state, 'claude-attempt.json'))?.attemptedAt]
    .some(value => { const age = +now - Date.parse(value); return age >= 0 && age < 60000; });
  if (!cacheFile || recent) return latest;
  const attemptedAt = now.toISOString();
  const previous = latest?.claude ? { ...quota(latest.claude), asOf: date(latest.claude.asOf ?? latest.updatedAt) } : null;
  // Persist the attempt before fetching, so a failed refresh is rate-limited too.
  if (!writeCache(cacheFile, { attemptedAt, claude: previous, stale: true })) return latest;
  let usage;
  try { usage = quota(await fetchUsage()); } catch { return latest; }
  if (!usage.fiveHour && !usage.week) return latest;
  const refreshed = { attemptedAt, updatedAt: attemptedAt, claude: { ...usage, asOf: attemptedAt }, stale: false };
  writeCache(cacheFile, refreshed);
  return refreshed;
}

async function claudeRow(load, state) {
  const auth = await claudeAuth();
  const cache = process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'Agents', 'accounts', 'claude-usage.json');
  // Use Orchestra's read-only usage client without rewriting its budget or rescanning Codex logs.
  // The client uses the default Claude OAuth credentials, not API keys or other config directories.
  let budget = null;
  if (auth?.loggedIn === true && auth.defaultOAuth) {
    const credentials = path.join(os.homedir(), '.claude', '.credentials.json');
    try {
      const modified = fs.statSync(credentials).mtimeMs;
      budget = await claudeBudget(state, cache, new Date(), async () =>
        (await load('claude-usage.mjs')).fetchClaudeUsage(), Math.floor(modified));
      if (fs.statSync(credentials).mtimeMs !== modified) budget = null;
    } catch { budget = null; }
  }
  const claude = budget?.claude;
  const stale = !freshBudget(budget, new Date());
  return {
    kind: 'claude', name: 'Claude', email: auth?.email ?? null, loggedIn: auth?.loggedIn ?? null,
    ...quota(claude), asOf: date(claude?.asOf ?? budget?.updatedAt),
    stale, status: auth?.loggedIn === false ? 'Sign in required' : auth?.loggedIn === true ? readiness(claude, new Date(), stale) : 'Unknown',
  };
}

export async function collect(root, now = new Date()) {
  const state = process.env.ORCHESTRA_STATE_DIR || path.join(os.homedir(), '.claude', 'orchestra');
  // Orchestra's helpers create their state directory if absent; a dashboard read must not.
  if (!fs.statSync(state, { throwIfNoEntry: false })?.isDirectory()) throw new Error('Orchestra has no local state yet');
  const load = name => import(pathToFileURL(path.join(root, 'lib', name)).href);
  const [
    { listSlots, defaultCodexHome, exhaustedUntil, sessionsDir, activeCodexSlots, loginInProgress },
    { probeAccount }, { cosInstanceDetails },
  ] = await Promise.all(['codex-accounts.mjs', 'codex-rpc.mjs', 'cos-instances.mjs'].map(load));
  const claude = claudeRow(load, state);
  const slots = listSlots().map(slot => ({ slot, key: homeKey(slot.home) }));
  const mainHome = defaultCodexHome();
  const mainKey = homeKey(mainHome);
  if (!slots.some(({ key }) => key === mainKey)) {
    slots.push({ slot: { name: 'Default', home: mainHome, primary: true }, key: mainKey });
  }
  const accounts = [], probes = new Map(), historical = new Map();
  for (let i = 0; i < slots.length; i += 2) {
    const batch = await Promise.all(slots.slice(i, i + 2).map(async ({ slot, key }) => {
      const shared = key === mainKey;
      const name = slot.primary ? 'Codex' : slot.name;
      const changing = loginInProgress(slot);
      let probe = null;
      const exists = fs.existsSync(slot.home);
      if (!changing && exists) {
        if (!probes.has(key)) probes.set(key, probeAccount(slot.home).catch(() => null));
        probe = await probes.get(key);
      }
      const sameIdentity = !probe?.email || !slot.email || probe.email.toLowerCase() === slot.email.toLowerCase();
      const loggedIn = !exists && !changing ? false : probe?.loggedIn ?? null;
      let usage = loggedIn !== false ? probe?.usage : null;
      if (!usage && loggedIn !== false && sameIdentity && !changing) {
        const directory = slot.primary && !process.env.ORCHESTRA_CODEX_SESSIONS ? path.join(slot.home, 'sessions') : sessionsDir(slot);
        const sessionKey = homeKey(directory);
        if (!historical.has(sessionKey)) historical.set(sessionKey, readRecentCodexUsage(directory));
        usage = historical.get(sessionKey);
      }
      return codexRow(slot, { loggedIn, usage, shared, live: Boolean(probe?.usage && usage),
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
