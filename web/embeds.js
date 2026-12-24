// What can be embedded and how it is written down. Free of the DOM so Node can test it: the builder
// at /embed writes these addresses and the framed page reads them back.

export const SHOWS = { leaderboard: 'Leaderboard', card: 'Profile card', badges: 'Badges', calendar: 'Calendar' };
export const OPTIONS = {
  by: { tokens: 'Tokens', commits: 'Commits', coding: 'Coding' },
  range: { '7d': '7 days', '30d': '30 days', all: 'All' },
  rows: { 3: '3', 5: '5', 10: '10' },
  data: { tokens: 'Tokens', commits: 'Commits', coding: 'Coding' },
  frame: { line: 'Line', pixel: 'Pixel', double: 'Double', window: 'Window', none: 'None' },
  color: { yellow: 'Yellow', orange: 'Orange', pink: 'Pink', periwinkle: 'Periwinkle', blue: 'Blue', teal: 'Teal', lime: 'Lime' },
  theme: { dark: 'Dark', light: 'Light' },
};
export const DEFAULTS = { show: 'leaderboard', handle: '', by: 'tokens', range: '30d', rows: '5', data: 'tokens', frame: 'line', color: 'yellow', theme: 'dark' };

const LOOK = ['frame', 'color', 'theme'];
const USES = { leaderboard: ['by', 'range', 'rows', ...LOOK], card: LOOK, badges: LOOK, calendar: ['data', ...LOOK] };
const WIDTH = { leaderboard: 480, card: 460, badges: 460, calendar: 790 };

/** The same rule phtt-server has for handles, so nothing else reaches the address or the snippet. */
export const isHandle = (s) => /^[a-z0-9_-]{2,32}$/.test(s);

/** The address of an embed. Defaults are left out to keep it short. */
export function embedPath(o) {
  const query = new URLSearchParams();
  if (o.show !== 'leaderboard' && o.show !== 'card') query.set('show', o.show);
  for (const key of USES[o.show]) if (o[key] !== DEFAULTS[key]) query.set(key, o[key]);
  const path = o.show === 'leaderboard' ? '/embed/leaderboard' : `/embed/u/${o.handle}`;
  return query.size ? `${path}?${query}` : path;
}

/** Reads an address back. Unknown values fall back to the default, and an address that names nothing is null. */
export function readEmbed(pathname, search) {
  const query = new URLSearchParams(search);
  const o = { ...DEFAULTS };
  for (const key of Object.keys(OPTIONS)) if (Object.hasOwn(OPTIONS[key], query.get(key) ?? '')) o[key] = query.get(key);
  const path = pathname.replace(/\/$/, '');
  if (path === '/embed/leaderboard') return o;
  const handle = path.startsWith('/embed/u/') ? path.slice('/embed/u/'.length) : '';
  if (!isHandle(handle)) return null;
  const show = query.get('show');
  return { ...o, handle, show: show === 'badges' || show === 'calendar' ? show : 'card' };
}

/** The HTML to paste. `color-scheme` keeps the page around the frame visible past its corners. */
export function snippet(o, origin, height) {
  const title = o.show === 'leaderboard' ? 'Token Tracker leaderboard' : `${o.handle} on Token Tracker`;
  const src = (origin + embedPath(o)).replaceAll('&', '&amp;');
  return `<iframe src="${src}" title="${title}" width="${WIDTH[o.show]}" height="${height}" loading="lazy" style="border:0;max-width:100%;color-scheme:light"></iframe>`;
}

export const embedWidth = (o) => WIDTH[o.show];
