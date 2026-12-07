// Four top tabs; each groups the views that belong together. A section is
// [view, sub-section or null, label]; the sub-section picks a part inside the view.
export const GROUPS = {
  live: [],
  projects: [['projects', 'desk', 'Desk'], ['projects', 'search', 'Search'], ['tasks', null, 'New task']],
  runs: [['activity', 'now', 'Needs you'], ['runs', 'receipts', 'Receipts'], ['runs', 'routing', 'Routing'],
    ['activity', 'history', 'History']],
  usage: [['accounts', null, 'Accounts'], ['tokens', null, 'Tokens']],
};

const owner = { projects: 'projects', tasks: 'projects', activity: 'runs', runs: 'runs', accounts: 'usage', tokens: 'usage' };
export const groupOf = view => owner[view] ?? 'live';

export const sectionKey = (view, section) => section ? `${view}:${section}` : view;

// Which section a top tab opens: the last one used there, else Needs you only when something needs you.
export function entrySection(group, last, needs = 0) {
  const sections = GROUPS[group] ?? [];
  const remembered = sections.find(([view, section]) => sectionKey(view, section) === last);
  if (remembered) return remembered;
  if (group === 'runs' && !needs) return sections[1];
  return sections[0];
}

export function subTabsHtml(group, current) {
  return (GROUPS[group] ?? []).map(([view, section, label]) => {
    const key = sectionKey(view, section);
    return `<button type="button" data-section="${key}" aria-pressed="${key === current}">${label}</button>`;
  }).join('');
}
