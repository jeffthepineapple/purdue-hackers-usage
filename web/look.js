// Pure helpers for the Customize panel, kept free of the DOM so Node can test them.
const STATS = ['rank', 'totals', 'commits', 'coding_s', 'active_days', 'best_day', 'streak'];

/** The owner's full data with a draft applied, minus what phtt-server would hold back from everyone else. */
export function asSeen(full, draft) {
  const p = { ...full, ...draft };
  if (!p.sections.includes('stats')) {
    for (const key of STATS) delete p[key];
    p.badges = p.badges.map((b) => ({ ...b, value: null }));
  }
  if (!p.sections.includes('badges')) delete p.badges;
  return p;
}

export const withScheme = (link) => (!link || /^[a-z][a-z0-9+.-]*:/i.test(link) ? link : `https://${link}`);

/** Swaps an item with its neighbor. */
export function move(list, id, by) {
  const i = list.indexOf(id);
  const j = i + by;
  if (i < 0 || j < 0 || j >= list.length) return list;
  const next = [...list];
  [next[i], next[j]] = [next[j], next[i]];
  return next;
}
