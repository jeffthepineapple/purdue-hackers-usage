import { $ } from './dom.js';
import { burst, counter, pop, sweep } from './kit/action.js';
import { liveFeed } from './kit/feed.js';
import { boardNote, codeOf, compact, controls, createStore, deepStats, exact, h, icon, isCode, keyed, liveState, member, METRICS, nowText, put, relTime, say, sign, upper } from './kit/kit.js';
import { lane, laneScale } from './kit/lane.js';
import { overtakes } from './kit/log.js';
import { currentUser, linkProfile, mountHeader } from './shell.js';

// Board: the leaderboard is the status board. Black and yellow only, so status reads from icon, words and fill.
const FRESH_MS = 3 * 60_000; // feed times are floored to the minute, so this is "the last two or three minutes"
const HOLD_MS = 2200; // a headline stays up at least this long unless something bigger lands
const CLIMB_MS = 8000;
const BIG_TOKENS = 1_000_000;
const store = createStore();
let scale;
let mine = null;
let hottest = null;

/* pixels per kind of change; pushes scale with their commits */
const BURST = { pr_opened: 18, pr_merged: 44, release: 64, review: 12, issue: 10, comment: 8, repo: 24 };

/** Swaps a cell's content behind a dither wipe, so a change is visible from across the room. */
function swap(el, id, ...kids) {
  if (el.dataset.id === id) return;
  const first = el.dataset.id === undefined;
  el.dataset.id = id;
  el.replaceChildren(...kids);
  if (first) return;
  el.classList.remove('wipe');
  void el.offsetWidth;
  el.classList.add('wipe');
}

const create = member(() => {
  const rank = h('span', { class: 'rank n' });
  const name = h('a', { class: 'name' });
  const you = h('span', { class: 'you', hidden: true }, 'you');
  const face = h('img', { class: 'face', alt: '', referrerpolicy: 'no-referrer', hidden: true, onload: () => (face.hidden = false), onerror: () => (face.hidden = true) });
  const now = h('span', { class: 'cell-now' });
  const code = h('span', { class: 'cell-code' });
  const track = lane();
  const value = h('span', { class: 'n big' });
  const recent = h('span', { class: 'n' });
  const flame = h('span', { class: 'flame', title: 'Most tokens in the last 15 minutes', hidden: true }, icon('fire'), h('span', { class: 'sr' }, 'Hottest right now.'));
  const climb = h('span', { class: 'climb', hidden: true }, icon('arrow-up-solid'), h('b', {}));
  const total = h('span', { class: 'value' }, value, h('span', { class: 'more' }, flame, recent));
  return {
    nodes: [rank, h('span', { class: 'who' }, face, name, you, climb), now, code, track, total, sign()],
    update(r, li) {
      rank.textContent = r.rank;
      name.textContent = r.handle;
      linkProfile(name, r);
      you.hidden = r.handle !== mine;
      if (r.picture && face.getAttribute('src') !== r.picture) face.src = r.picture;
      swap(now, r.live?.model ?? (r.live ? 'unknown' : 'idle'), h('b', {}, r.live ? (r.live.model ?? 'Unknown model') : 'Idle'), h('small', { class: 'n' }));
      swap(code, r.code?.key ?? '-', ...(r.code ? [icon(codeOf(r.code).icon), h('b', {}, upper(say(r.code))), h('small', { class: 'n' })] : [h('b', {}, 'No recent changes')]));
      track.update(r, scale);
      put(value, METRICS[r.by].show(r.value), METRICS[r.by].full(r.value));
      put(recent, r.live ? nowText(r) : '');
      flame.hidden = r.handle !== hottest;
      li.act = (e, amount) => {
        sweep(li.querySelector('summary'));
        if (e.kind === 'tokens') pop(total, `+${compact(amount)}`);
        else if (isCode(e)) burst(code, BURST[e.what] ?? Math.min(36, 10 + (e.delta || 1) * 4));
      };
      li.climbed = (places) => {
        climb.lastChild.textContent = places;
        climb.hidden = false;
        clearTimeout(li.climbTimer);
        li.climbTimer = setTimeout(() => (climb.hidden = true), CLIMB_MS);
        burst(name, 40);
      };
      li.settle = () => (climb.hidden = true);
      li.ages = () => {
        if (r.live) now.lastChild.textContent = relTime(r.live.last_ms);
        if (r.code) code.lastChild.textContent = relTime(r.code.at_ms);
        code.classList.toggle('fresh', !!r.code && Date.now() - r.code.at_ms < FRESH_MS);
      };
      li.ages();
    },
  };
}, 'line');

const updated = h('span', { class: 'n' });
const latest = h('p', { class: 'latest' });
const sum = h('b', { class: 'n' });
const sumLabel = h('span', {});
const total = counter(sum, exact);
const list = h('ol', { class: 'board', 'aria-label': 'Leaderboard with live status' });
const unit = h('span', {});
const rowOf = (handle) => list._keyed?.get(handle);

/* The headline: bigger news interrupts, smaller news waits its turn. */
const headline = { weight: 0, at: 0 };
function shout(id, name, text, weight) {
  if (Date.now() - headline.at < HOLD_MS && weight < headline.weight) return;
  Object.assign(headline, { weight, at: Date.now() });
  swap(latest, id, icon(name), h('span', {}, text));
}
const LOUD = { pr_merged: 3, release: 4, repo: 3 };
function announce(e, amount) {
  if (isCode(e)) shout(e.key, codeOf(e).icon, `${e.handle} ${say(e)}${LOUD[e.what] || e.delta >= 5 ? '!' : ''}`, LOUD[e.what] ?? 2);
  else if (e.kind === 'tokens' && amount >= BIG_TOKENS) shout(`${e.key}|${e.tokens}`, 'fire', `${e.handle} just burned ${compact(amount)} tokens!`, 2);
}

const feed = liveFeed(store, (e, amount) => {
  rowOf(e.handle)?.act(e, amount);
  announce(e, amount);
});
$('#controls').append(h('div', { class: 'beat' }, liveState(store), updated), controls(store));
$('#latest-slot').replaceWith(h('div', { class: 'news' }, latest, h('p', { class: 'sum' }, sum, sumLabel)));
$('#cols').append(feed.el, h('div', {},
  h('div', { class: 'cols-head', 'aria-hidden': 'true' }, h('span', {}, 'Right now'), h('span', {}, 'Last code change'), h('span', { class: 'ends' }, h('span', {}, '15 min ago'), h('span', {}, 'now')), unit),
  boardNote(store), list));
$('#stats-slot').replaceWith(deepStats());

/* Data arrives every 5 seconds. Ages move every second in between. */
function ages() {
  if (store.s.updated) updated.textContent = `updated ${Math.max(0, Math.round((Date.now() - store.s.updated) / 1000))} s ago`;
  for (const li of list.children) li.ages?.();
  feed.ages();
}

const SUM_LABEL = { tokens: 'tokens', commits: 'commits', coding: 'hours of coding' };
const RANGE_LABEL = { '7d': 'in 7 days', '30d': 'in 30 days', all: 'all time' };
let before = { mode: '', order: [] };

/** Celebrates anyone who moved up since the last draw of the same ranking. */
function celebrate(s, mode) {
  const order = s.rows.map((r) => r.handle);
  if (before.mode !== mode) for (const li of list.children) li.settle();
  const ups = before.mode === mode ? overtakes(before.order, s.rows) : [];
  for (const { handle } of ups) rowOf(handle)?.climbed(before.order.indexOf(handle) - order.indexOf(handle));
  if (ups[0]) shout(`up|${ups[0].handle}|${ups[0].rank}|${Date.now()}`, 'arrow-up-solid', ups[0].rank === 1 ? `${ups[0].handle} takes #1 from ${ups[0].passed}!` : `${ups[0].handle} passes ${ups[0].passed} for #${ups[0].rank}!`, 5);
  before = { mode, order };
}

function draw(s) {
  scale = laneScale(s);
  hottest = s.live?.users.reduce((a, b) => (b.recent > (a?.recent ?? 0) ? b : a), null)?.handle ?? null;
  unit.textContent = METRICS[s.by].label;
  keyed(list, s.rows, (r) => r.handle, create, 520);
  // The rows of a range the visitor just left stay up until its answer lands, so key on that answer.
  const mode = `${s.shown}|${s.by}`;
  if (s.rows.length) {
    const all = s.rows.reduce((n, r) => n + r.value, 0);
    total.set(s.by === 'coding' ? Math.floor(all / 3600) : all, mode !== before.mode);
    sumLabel.textContent = `${SUM_LABEL[s.by]} ${RANGE_LABEL[s.shown]}`;
    celebrate(s, mode);
  }
  if (s.live && !headline.at) {
    const top = s.log.find(isCode);
    if (top) announce(top);
    else swap(latest, '-', h('span', {}, 'Waiting for the next commit'));
  }
  ages();
}
store.subscribe(draw);
setInterval(ages, 1000);
store.start();

const me = await currentUser().catch(() => null);
mountHeader(me);
mine = me?.user.handle ?? null;
draw(store.s);
