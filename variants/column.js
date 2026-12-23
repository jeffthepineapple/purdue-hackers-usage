import { badge, boardNote, clock, codeOf, codeTotals, compact, controls, createStore, deepStats, exact, h, isCode, keyed, liveState, member, METRICS, plural, span, page, put, reduced, relTime, say, sign } from '/kit/kit.js';

// Column: the brand's 480px measure. Sentences first, one line per member, a card that follows the pointer.
const store = createStore();

/* reveal-row card: a preview on hover, the full detail on click */
const cName = h('strong', {});
const cBar = h('div', { class: 'split' }, ...['input', 'output', 'cache_read', 'cache_write'].map((k) => h('i', { class: `k-${k}` })));
const cText = h('p', {});
const card = h('div', { class: 'card', 'aria-hidden': 'true' }, h('div', { class: 'dither' }, cBar), cName, cText);
const pos = { x: 0, y: 0, tx: 0, ty: 0, raf: 0 };
function aim(e) {
  const { offsetWidth: w, offsetHeight: ht } = card;
  pos.tx = e.clientX + 24 + w > innerWidth - 12 ? e.clientX - 24 - w : e.clientX + 24;
  pos.ty = Math.min(e.clientY + 16, innerHeight - ht - 12);
}
function glide() {
  const k = reduced.matches ? 1 : 0.22;
  pos.x += (pos.tx - pos.x) * k;
  pos.y += (pos.ty - pos.y) * k;
  card.style.translate = `${pos.x}px ${pos.y}px`;
  pos.raf = card.classList.contains('show') ? requestAnimationFrame(glide) : 0;
}
function preview(li, get) {
  const box = li.firstChild.firstChild; // summary only, so the open detail stays clear
  box.addEventListener('pointerenter', (e) => {
    const r = get();
    if (!r || e.pointerType !== 'mouse') return;
    ['input', 'output', 'cache_read', 'cache_write'].forEach((k, i) => cBar.children[i].style.setProperty('--v', r[k] / (r.total || 1)));
    cName.textContent = r.live ? `${r.handle} is on ${r.live.model ?? 'an unknown model'}` : `${r.handle} is idle`;
    cText.textContent = r.code ? `Last code change: ${say(r.code)}, ${relTime(r.code.at_ms)}.` : `${exact(r.commits)} commits in this range, none recently.`;
    aim(e);
    if (!card.classList.contains('show')) Object.assign(pos, { x: pos.tx, y: pos.ty });
    card.classList.add('show');
    pos.raf ||= requestAnimationFrame(glide);
  });
  box.addEventListener('pointermove', aim);
  box.addEventListener('pointerleave', () => card.classList.remove('show'));
  box.addEventListener('click', () => card.classList.remove('show'));
}

const build = member(() => {
  const name = h('span', { class: 'name' });
  const mark = h('span', { class: 'mark' });
  const value = h('span', { class: 'n' });
  let shown;
  return { nodes: [name, mark, value, sign()], update(r) {
    name.textContent = r.handle;
    put(value, METRICS[r.by].show(r.value), METRICS[r.by].full(r.value));
    if (shown === (r.code?.key ?? '-')) return;
    shown = r.code?.key ?? '-';
    mark.replaceChildren(...(r.code ? [badge(r.code)] : []));
  } };
});
const create = () => {
  const li = build();
  const update = li.update;
  let row;
  li.update = (r) => update((row = r));
  preview(li, () => row);
  return li;
};

const people = h('ol', { class: 'people', 'aria-label': 'Leaderboard' });
const code = h('ol', { class: 'code', 'aria-label': 'Latest code changes' });
const intro = h('p', { class: 'intro' });
const none = h('p', { hidden: true }, 'No recent code changes.');
page('v-column',
  h('div', { class: 'measure' }, h('div', { class: 'title' }, h('h1', {}, 'Token leaderboard'), liveState(store)), intro, controls(store), boardNote(store), people,
    h('section', {}, h('h2', {}, 'Code changes'), none, code)),
  deepStats(), card);

const change = (e) => {
  const li = h('li', {}, h('time', { class: 'n' }, clock(e.at_ms)), h('span', {}, h('b', { class: 'dot', 'data-c': codeOf(e).c }), `${e.handle} ${say(e)}`));
  return li;
};
store.subscribe((s) => {
  keyed(people, s.rows, (r) => r.handle, create);
  if (!s.live) return;
  const changes = s.log.filter(isCode).slice(0, 12);
  none.hidden = changes.length > 0;
  keyed(code, changes, (e) => e.key, change);
  const t = codeTotals(s);
  const [a, b] = s.rows;
  const lead = a && b ? ` ${a.handle} leads ${b.handle} by ${METRICS[s.by].show(b.gap)}${s.by === 'coding' ? '' : ` ${s.by}`}.` : '';
  intro.textContent = `${s.live.active_users} ${s.live.active_users === 1 ? 'person has' : 'people have'} used ${compact(s.live.tokens)} tokens in the last 15 minutes. ${plural(t.commits, 'commit')} landed in the last ${span(s)}.${lead}`;
});
store.start();
