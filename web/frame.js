// The page inside an iframe on someone else's site. It asks for data without the visitor's session,
// so it can only show what everyone may see, wherever it is framed.
import { badgeIcon, collection, family } from './badges.js';
import { $, h } from './dom.js';
import { DEFAULTS, OPTIONS, readEmbed } from './embeds.js';
import { compact, duration, exact, rowTotal } from './format.js';
import { renderHeatmap } from './heatmap.js';

const o = readEmbed(location.pathname, location.search);
const root = $('#frame');
const inside = h('div', { class: 'inside' });
const out = (href, attrs, ...kids) => h('a', { href, target: '_blank', rel: 'noopener', ...attrs }, ...kids);
const credit = () => h('p', { class: 'end cut' }, out('/', {}, 'Token Tracker for Purdue Hackers (unofficial)'));
const days = (n) => `${exact(n)} ${n === 1 ? 'day' : 'days'}`;

function face(name, picture) {
  const initial = name.charAt(0).toUpperCase();
  return h('span', { class: 'avatar', 'aria-hidden': 'true' }, picture
    ? h('img', { src: picture, alt: '', referrerpolicy: 'no-referrer', onerror: (e) => e.currentTarget.replaceWith(initial) }) : initial);
}

const person = (p, line) => h('header', { class: 'person' }, face(p.handle, p.picture),
  h('div', {}, h('h1', {}, out(`/u/${p.handle}`, {}, p.handle)), line && h('p', { class: 'n by-line' }, line)));

const tile = (b) => h('span', { class: 'tile', title: `${b.title}, level ${b.level} of ${b.max}` }, badgeIcon(b));
const badgeItem = (b, ...more) => h('li', { class: 'earned', 'data-family': b.family, 'data-level': b.frame }, tile(b), ...more);

/** Earned badges in the order the profile page has them: pinned first, then the highest levels. */
function earned(p) {
  const pins = (p.pins ?? []).map(family);
  const place = (b) => (pins.includes(b.family) ? pins.indexOf(b.family) : pins.length + 1 - b.level / b.max);
  return collection(p.badges ?? []).filter((b) => b.earned).sort((a, b) => place(a) - place(b));
}

function card(p) {
  const got = earned(p);
  const stat = (label, value) => h('div', {}, h('dt', {}, label), h('dd', {}, value));
  return [person(p, p.rank && `#${p.rank} in the last 30 days`),
    p.totals && h('dl', { class: 'stats' }, stat('Tokens', compact(rowTotal(p.totals))), stat('Streak', days(p.streak.current)), stat('Active days', exact(p.active_days))),
    got.length > 0 && h('ul', { class: 'icons', 'aria-label': 'Badges' }, got.map((b) => badgeItem(b, h('span', { class: 'sr' }, `${b.title}, level ${b.level} of ${b.max}`))))];
}

function badges(p) {
  const got = earned(p);
  return [person(p, got.length ? `${got.length} ${got.length === 1 ? 'badge' : 'badges'}` : 'No badges to show'),
    got.length > 0 && h('ul', { class: 'named' }, got.map((b) => badgeItem(b, h('div', {}, h('p', {}, b.title), h('p', { class: 'n' }, `Level ${b.level} of ${b.max}`)))))];
}

const UNIT = { tokens: (n) => `${compact(n)} tokens`, commits: (n) => `${exact(n)} ${n === 1 ? 'commit' : 'commits'}`, coding: (n) => `${duration(n)} of coding` };

/** What phtt-server calls each kind of day. */
const SERIES = { tokens: 'tokens', commits: 'github', coding: 'wakatime' };

function calendar(p) {
  if (!p.days) return [person(p, 'Calendar is hidden')];
  const heat = h('div', {});
  const scroll = h('div', { class: 'heat-scroll', tabindex: '0', role: 'region', 'aria-label': 'Activity calendar' }, heat);
  const say = (n) => `${UNIT[o.data](n)} in the last year`;
  const sum = renderHeatmap(heat, p.days[SERIES[o.data]] ?? [], { describe: say, onHover: () => {} });
  return [person(p, say(sum)), scroll];
}

const VALUE = { tokens: (e) => compact(e.total), commits: (e) => exact(e.commits), coding: (e) => duration(e.coding_s) };

function leaderboard({ entries }) {
  const title = { tokens: 'Token leaderboard', commits: 'Commit leaderboard', coding: 'Coding leaderboard' }[o.by];
  return [h('header', {}, h('h1', {}, out('/', {}, title)), h('p', { class: 'n by-line' }, o.range === 'all' ? 'All time' : `Last ${OPTIONS.range[o.range]}`)),
    h('ol', { class: 'rows', 'data-rows': o.rows }, entries.slice(0, Number(o.rows)).map((e, i) =>
      h('li', {}, h('span', { class: 'n' }, String(i + 1)), face(e.handle, e.picture),
        e.profile === 'public' ? out(`/u/${e.handle}`, { class: 'cut' }, e.handle) : h('span', { class: 'cut' }, e.handle), h('span', {}, VALUE[o.by](e)))))];
}

const DRAW = { leaderboard, card, badges, calendar };

async function load() {
  const url = o.show === 'leaderboard' ? `/api/leaderboard?range=${o.range}&by=${o.by}` : `/api/public/users/${o.handle}`;
  const res = await fetch(url, { credentials: 'omit' });
  if (res.ok) return { state: 'ok', kids: DRAW[o.show](await res.json()) };
  if (res.status === 404) return { state: 'gone', kids: [h('p', {}, `${o.handle} has no public profile.`)] };
  throw new Error(`HTTP ${res.status}`);
}

/** `data-state` tells the builder how it went. */
function show({ state, kids }) {
  document.documentElement.dataset.state = state;
  inside.replaceChildren(...kids.filter(Boolean), credit());
  root.hidden = false;
}

async function refresh() {
  try {
    show(await load());
  } catch {
    // Keep what is already up: the next round may work.
    if (document.documentElement.dataset.state !== 'ok') show({ state: 'error', kids: [h('p', {}, 'Token Tracker could not be reached.')] });
  }
}

const look = o ?? DEFAULTS;
document.documentElement.dataset.theme = look.theme;
root.dataset.frame = look.frame;
root.dataset.accent = look.color;
root.append(h('div', { class: 'title-bar', 'aria-hidden': 'true' }, h('span', { class: 'cut' }, look.handle || 'leaderboard'), h('i'), h('i'), h('i')), inside);
if (!o) show({ state: 'gone', kids: [h('p', {}, 'There is nothing to embed at this address.')] });
else {
  await refresh();
  // A board moves all day. A profile does not need to.
  if (o.show === 'leaderboard') setInterval(() => document.hidden || refresh(), 60_000);
}
