const exact = new Intl.NumberFormat('en-US', { maximumFractionDigits: 2 });
const compact = new Intl.NumberFormat('en-US', { maximumSignificantDigits: 3 });
const UNITS = ['', 'k', 'M', 'B', 'T', 'Q'];
const COS_NO_PROJECT = 'CoS chats (no project)';

export const exactTokens = number => exact.format(number);

export function compactTokens(number) {
  let unit = 0;
  while (number >= 999.5 && unit < UNITS.length - 1) {
    number /= 1000;
    unit++;
  }
  return unit ? `${compact.format(number)} ${UNITS[unit]}` : exactTokens(number);
}

export function rankUsage(rows, dimension) {
  const grouped = new Map();
  for (const row of rows) {
    const estimate = Boolean(row.estimate);
    const label = row[dimension] || (dimension === 'project' && estimate ? COS_NO_PROJECT : 'Unknown');
    const key = JSON.stringify([label, estimate]);
    if (!grouped.has(key)) grouped.set(key, { label, estimate, total: 0 });
    grouped.get(key).total += row.total;
  }
  const unassigned = row => dimension === 'project' && row.estimate && row.label === COS_NO_PROJECT;
  return [...grouped.values()].sort((a, b) =>
    Number(unassigned(a)) - Number(unassigned(b)) || b.total - a.total || a.label.localeCompare(b.label));
}

export function dailySeries(rows, from, to) {
  const series = new Map();
  for (const row of rows) {
    if (!series.has(row.day)) series.set(row.day, { day: row.day, claude: 0, codex: 0, estimate: 0 });
    const key = row.source === 'claude' || row.source === 'codex' ? row.source : 'estimate';
    series.get(row.day)[key] += row.total;
  }
  const result = [];
  // These are already local calendar dates. UTC arithmetic steps over DST without shifting a label.
  for (const date = new Date(`${from}T00:00:00Z`); Number.isFinite(+date); date.setUTCDate(date.getUTCDate() + 1)) {
    const day = date.toISOString().slice(0, 10);
    if (day > to) break;
    result.push(series.get(day) ?? { day, claude: 0, codex: 0, estimate: 0 });
  }
  return result;
}

export function splitUsage(row) {
  return [
    ['Input', row.input], ['Cache read', row.cacheRead], ['Cache write', row.cacheWrite],
    ['Output', row.output], ['Reasoning', row.reasoning],
  ].filter(([, value]) => value > 0);
}
