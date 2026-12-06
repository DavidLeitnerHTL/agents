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
