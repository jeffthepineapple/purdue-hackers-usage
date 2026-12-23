import { badge, boardNote, CODE, codeOf, codeTotals, controls, createStore, deepStats, detail, h, icon, keyed, liveState, member, nowText, plural, span, METRICS, page, put, relTime, say, sign } from '/kit/kit.js';
import { squarify } from './squarify.js';

// Map: tile area is the ranked number, tile colour is the member's latest code change.
const MIN_SHARE = 0.018; // below this a tile cannot hold a name, so the member goes to the list under the map
const store = createStore();
const map = h('ol', { class: 'map', 'aria-label': 'Leaderboard, largest share first' });
const small = h('ol', { class: 'small' });
const smallBox = h('section', { class: 'rest' }, h('h2', {}, 'Too small to map'), small);
const legend = h('ul', { class: 'legend' }, ...['push', 'pr_opened', 'pr_merged', 'review', 'issue', 'release'].map((k) => h('li', { 'data-c': CODE[k].c }, icon(CODE[k].icon), h('span', {}, CODE[k].label))), h('li', { 'data-c': 'none' }, h('span', {}, 'No recent changes')));

/* one dialog, bound to whichever tile opened it */
const dTitle = h('h2', { id: 'd-title' });
const dMeta = h('p', { class: 'd-meta' });
const dBody = detail();
const dialog = h('dialog', { class: 'sheet', 'aria-labelledby': 'd-title', onclick: (e) => e.target === dialog && dialog.close() },
  h('div', { class: 'sheet-in' }, h('header', {}, h('div', {}, dTitle, dMeta), h('button', { class: 'icon-btn', type: 'button', 'aria-label': 'Close', onclick: () => dialog.close() }, icon('times'))), dBody));
let open = null;
const fillDialog = () => {
  const r = store.s.rows.find((x) => x.handle === open);
  if (!r) return;
  dTitle.textContent = r.handle;
  dMeta.textContent = `Rank ${r.rank}, ${METRICS[r.by].full(r.value)}, ${(r.share * 100).toFixed(1)}% of the board. ${r.code ? `Last code change: ${say(r.code)}, ${relTime(r.code.at_ms)}.` : 'No recent code changes.'}`;
  dBody.update(r);
};

function tile() {
  const name = h('strong', { class: 'name' });
  const rank = h('span', { class: 'n rank' });
  const value = h('span', { class: 'n value' });
  const code = h('span', { class: 'code' });
  const live = h('span', { class: 'n live-now' });
  let handle;
  const btn = h('button', { type: 'button', class: 'tile', 'aria-haspopup': 'dialog', onclick: () => { open = handle; fillDialog(); dialog.showModal(); } },
    h('span', { class: 'top' }, name, rank), value, h('span', { class: 'bottom' }, code, live));
  const li = h('li', {}, btn);
  let shown;
  li.update = ({ item: r, x, y, w, h: ht }) => {
    handle = r.handle;
    for (const [k, v] of Object.entries({ left: x, top: y, width: w, height: ht })) li.style[k] = `${v}px`;
    // Fit one line: Pixel Hackers runs about 0.6em a character, Inconsolata 0.5em.
    const size = w < 170 || ht < 120 ? 's' : w < 260 || ht < 150 ? 'm' : 'l';
    const text = METRICS[r.by].show(r.value);
    const room = w - (size === 's' ? 18 : 38);
    btn.dataset.size = size;
    btn.style.setProperty('--name', `${Math.min(96, ht * 0.3, (room - (size === 's' ? 0 : 36)) / (r.handle.length * 0.6))}px`);
    btn.style.setProperty('--value', `${Math.min(64, ht * 0.22, room / (text.length * 0.52))}px`);
    btn.dataset.c = r.code ? codeOf(r.code).c : 'none';
    btn.classList.toggle('on', !!r.live);
    name.textContent = r.handle;
    rank.textContent = `#${r.rank}`;
    put(value, METRICS[r.by].show(r.value), METRICS[r.by].full(r.value));
    live.textContent = r.live ? nowText(r) : '';
    const id = r.code?.key ?? '-';
    if (shown !== id) {
      code.replaceChildren(...(r.code ? [icon(codeOf(r.code).icon), h('span', {}, `${say(r.code)[0].toUpperCase()}${say(r.code).slice(1)}`)] : ['No recent changes']));
      if (shown !== undefined && r.code) { btn.classList.remove('hit'); void btn.offsetWidth; btn.classList.add('hit'); }
      shown = id;
    }
  };
  return li;
}

const smallRow = member(() => {
  const name = h('strong', {});
  const status = h('span', {});
  const value = h('span', { class: 'n' });
  return { nodes: [h('span', { class: 'who' }, name, status), value, sign()], update(r) {
    name.textContent = `#${r.rank} ${r.handle}`;
    status.replaceChildren(badge(r.code));
    put(value, METRICS[r.by].show(r.value), METRICS[r.by].full(r.value));
  } };
});

const sums = h('p', { class: 'sums' });
page('v-map',
  h('div', { class: 'head' }, h('h1', {}, 'Token map'), h('div', { class: 'side' }, liveState(store), controls(store))),
  h('div', { class: 'under' }, sums, legend), boardNote(store), map, smallBox, deepStats(), dialog);

function draw(s) {
  const big = s.rows.filter((r) => r.share >= MIN_SHARE);
  const rest = s.rows.filter((r) => r.share < MIN_SHARE);
  map.hidden = !big.length;
  const tiles = squarify(big.map((r) => ({ ...r, area: r.share })), map.clientWidth, map.clientHeight);
  keyed(map, tiles, (t) => t.item.handle, tile);
  smallBox.hidden = !rest.length;
  keyed(small, rest, (r) => r.handle, smallRow);
  if (dialog.open) fillDialog();
  if (!s.live) return;
  const t = codeTotals(s);
  sums.textContent = `Bigger tile, more ${METRICS[s.by].label.toLowerCase()}. Colour is the latest code change. Last ${span(s)}: ${plural(t.commits, 'commit')}, ${plural(t.pr_opened, 'pull request')} opened, ${t.pr_merged} merged, ${plural(t.review, 'review')}.`;
}
store.subscribe(draw);
new ResizeObserver(() => draw(store.s)).observe(map);
store.start();
