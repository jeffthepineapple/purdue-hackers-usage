import { badge, boardNote, clock, codeOf, codeTotals, compact, createStore, deepStats, detail, h, icon, isCode, keyed, liveState, member, nowText, span, METRICS, page, put, relTime, say, sign, controls, toggle } from '/kit/kit.js';

// Log: code changes lead, tokens are the quiet line under each minute, standings stay in view.
const store = createStore();
let filter = 'all';

function entry(e) {
  const c = codeOf(e);
  const x = h('div', { class: 'x' });
  const ago = h('span', { class: 'n' });
  let inner;
  const fill = () => {
    const row = store.s.rows.find((r) => r.handle === e.handle);
    if (!row) return x.replaceChildren('No leaderboard numbers for this member in this range.');
    if (!inner) x.replaceChildren((inner = detail()));
    inner.update(row);
  };
  const box = h('details', {}, h('summary', {},
    h('span', { class: 'node', 'data-c': c.c }, icon(c.icon)),
    h('span', { class: 'line' }, h('strong', {}, e.handle), ` ${say(e)}`), ago, sign()), x);
  box.addEventListener('toggle', () => box.open && fill());
  const li = h('li', { class: 'change' }, box);
  li.update = () => {
    ago.textContent = relTime(e.at_ms);
    if (box.open) fill();
  };
  return li;
}

/* one line per minute for tokens and coding time */
function usage() {
  const p = h('p', {});
  const li = h('li', { class: 'usage' }, h('span', { class: 'node small', 'aria-hidden': 'true' }), p);
  li.update = ({ list }) => {
    const text = list.map((e) => (e.kind === 'tokens' ? `${e.handle} ${compact(e.tokens)}` : `${e.handle} coded ${Math.round(e.delta / 60)} min`)).join(', ');
    p.textContent = text;
    p.title = list.map((e) => `${e.handle} ${say(e)}`).join('\n');
  };
  return li;
}

function minuteBlock(m) {
  const items = h('ol', { class: 'items' });
  const li = h('li', { class: 'minute' }, h('time', { class: 'n', datetime: new Date(m.at).toISOString() }, clock(m.at)), items);
  li.update = ({ code, use }) => keyed(items, [...code, ...(use.length ? [{ key: 'use', list: use }] : [])], (e) => e.key, (e) => (e.key === 'use' ? usage() : entry(e)));
  return li;
}

const title = h('h2', { id: 'now-h' }, 'Last 15 minutes');
const stream = h('ol', { class: 'stream', 'aria-label': 'Activity by minute, newest first' });
const quiet = h('p', { class: 'quiet', hidden: true }, 'Nothing here yet. New activity shows up on its own.');
const standings = h('ol', { class: 'standings' });
const tally = {};
const count = (k, label) => h('div', { 'data-c': { commits: 'lime', pr_opened: 'blue', pr_merged: 'purple', review: 'yellow' }[k] }, (tally[k] = h('dd', { class: 'n' }, '0')), h('dt', {}, label));

const row = member(() => {
  const rank = h('span', { class: 'n' });
  const name = h('strong', {});
  const value = h('span', { class: 'n v' });
  const status = h('span', { class: 'status' });
  const bar = h('i', { class: 'share', 'aria-hidden': 'true' });
  let shown;
  return { nodes: [rank, name, value, sign(), status, bar], update(r) {
    rank.textContent = r.rank;
    name.textContent = r.handle;
    put(value, METRICS[r.by].show(r.value), METRICS[r.by].full(r.value));
    bar.style.setProperty('--w', r.ofTop);
    const id = `${r.code?.key}|${r.live?.recent}`;
    if (id === shown) return;
    shown = id;
    status.replaceChildren(badge(r.code), h('span', { class: 'n' }, nowText(r)));
  } };
});

page('v-log',
  h('div', { class: 'head' }, h('h1', {}, 'Commit log'), liveState(store)),
  h('dl', { class: 'tally', 'aria-label': 'Recent code changes' }, count('commits', 'commits pushed'), count('pr_opened', 'pull requests opened'), count('pr_merged', 'pull requests merged'), count('review', 'reviews')),
  h('div', { class: 'cols' },
    h('section', { 'aria-labelledby': 'now-h' }, h('div', { class: 'bar-head' }, title,
      toggle('Show', [['all', 'Everything'], ['code', 'Code'], ['use', 'Tokens']], filter, (v) => ((filter = v), draw(store.s)))), quiet, stream),
    h('aside', { 'aria-labelledby': 'st-h' }, h('div', { class: 'bar-head' }, h('h2', { id: 'st-h' }, 'Leaderboard')), controls(store), boardNote(store), standings)),
  deepStats());

function draw(s) {
  const minutes = new Map();
  for (const e of s.log) {
    const m = minutes.get(e.at_ms) ?? { at: e.at_ms, code: [], use: [] };
    if (isCode(e)) filter !== 'use' && m.code.push(e);
    else filter !== 'code' && m.use.push(e);
    minutes.set(e.at_ms, m);
  }
  const shown = [...minutes.values()].filter((m) => m.code.length || m.use.length);
  title.textContent = `Last ${span(s)}`;
  keyed(stream, shown, (m) => m.at, minuteBlock);
  quiet.hidden = !s.live || shown.length > 0;
  keyed(standings, s.rows, (r) => r.handle, row);
  for (const [k, n] of Object.entries(codeTotals(s))) put(tally[k], String(n));
}
store.subscribe(draw);
store.start();
