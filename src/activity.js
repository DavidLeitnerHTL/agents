const RECENT_MS = 12 * 60 * 60 * 1000;

// A dismissal belongs to an occurrence, not the whole session.
export const needOccurrence = row => row.occurrence ?? JSON.stringify([row.at, row.reason]);

export function parseDismissals(raw) {
  try {
    const entries = JSON.parse(raw);
    if (Array.isArray(entries)) return new Map(entries.filter(entry =>
      Array.isArray(entry) && entry.length === 2 && entry.every(value => typeof value === 'string')));
  } catch {}
  return new Map();
}

export function visibleNeeds(rows, dismissed, now) {
  return rows.filter(row => {
    const age = now - Date.parse(row.at);
    return (row.active === true || (age >= 0 && age <= RECENT_MS))
      && dismissed.get(row.id) !== needOccurrence(row);
  });
}

// Only visible inactive rows can expire without a new backend event.
export function nextNeedsExpiry(rows) {
  return rows.reduce((next, row) => row.active === true ? next
    : Math.min(next, Date.parse(row.at) + RECENT_MS + 1), Infinity);
}

export const COS_DOWN = 'CoS was unavailable';

// Several runs that stopped only because CoS was offline are one problem, shown as one row.
export function groupNeeds(rows) {
  const down = rows.filter(row => row.reason === COS_DOWN);
  if (down.length < 2) return rows;
  const projects = [...new Set(down.map(row => row.project).filter(Boolean))];
  const group = {
    id: 'group:cos-unavailable', at: down[0].at, active: false, action: 'details',
    title: `${down.length} CoS runs stopped`, titleInfo: null, source: 'CoS', reason: COS_DOWN,
    project: projects.slice(0, 3).join(', ') + (projects.length > 3 ? ` +${projects.length - 3}` : ''),
    members: down,
  };
  const first = rows.indexOf(down[0]);
  return rows.flatMap((row, index) => index === first ? [group] : row.reason === COS_DOWN ? [] : [row]);
}
