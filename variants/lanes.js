import { badge, boardNote, codeTotals, compact, controls, createStore, deepStats, h, nowText, plural, span, keyed, liveState, member, METRICS, page, put, sign } from '/kit/kit.js';
import { lane, laneScale } from '/kit/lane.js';

// Lanes: each ranked row is also a track of the last 15 minutes, one cell a minute, newest on the right.
const store = createStore();
let scale;

const create = member(() => {
  const rank = h('span', { class: 'rank n' });
  const name = h('strong', { class: 'name' });
  const status = h('span', { class: 'status' });
  const track = lane();
  const commits = h('span', { class: 'n' });
  const value = h('span', { class: 'n big' });
  const recent = h('span', { class: 'n recent-now' });
  let shown;
  return {
    nodes: [rank, h('span', { class: 'who' }, name, status), track, h('span', { class: 'commits' }, commits), h('span', { class: 'value' }, value, recent), sign()],
    update(r) {
      const m = METRICS[r.by];
      rank.textContent = r.rank;
      name.textContent = r.handle;
      if (shown !== (r.code?.key ?? '-')) status.replaceChildren(badge(r.code));
      shown = r.code?.key ?? '-';
      track.update(r, scale);
      put(commits, plural(r.commits, 'commit'));
      put(value, m.show(r.value), m.full(r.value));
      put(recent, nowText(r));
    },
  };
});

const list = h('ol', { class: 'lanes', 'aria-label': 'Leaderboard' });
const sums = h('p', { class: 'sums' });
page('v-lanes',
  h('div', { class: 'head' }, h('div', {}, h('h1', {}, 'Token leaderboard'), sums), h('div', { class: 'side' }, liveState(store), controls(store))),
  h('div', { class: 'axis n', 'aria-hidden': 'true' }, h('span', {}, '15 min ago'), h('span', {}, 'now')),
  boardNote(store), list, deepStats());

store.subscribe((s) => {
  scale = laneScale(s);
  keyed(list, s.rows, (r) => r.handle, create);
  if (!s.live) return;
  const t = codeTotals(s);
  sums.textContent = `${compact(s.live.tokens)} tokens in the last 15 minutes. ${plural(t.commits, 'commit')} pushed, ${plural(t.pr_opened, 'pull request')} opened and ${t.pr_merged} merged in the last ${span(s)}.`;
});
store.start();
