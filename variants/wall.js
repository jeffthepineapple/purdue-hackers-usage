import { boardNote, badge, codeOf, codeTotals, compact, controls, createStore, deepStats, h, icon, isCode, keyed, liveState, member, nowText, plural, span, METRICS, page, put, relTime, say, sign } from '/kit/kit.js';

// Wall: one screen for the projector. Rank is type size, code changes stack on the right, tokens run along the floor.
const TOP = 6;
const store = createStore();
const create = member(() => {
  const name = h('strong', { class: 'name' });
  const status = h('span', { class: 'status' });
  const value = h('span', { class: 'n value' });
  const now = h('span', { class: 'n now' });
  let shown;
  return { nodes: [h('span', { class: 'who' }, name, status), h('span', { class: 'nums' }, value, now), sign()], update(r) {
    name.textContent = r.handle;
    put(value, METRICS[r.by].show(r.value), METRICS[r.by].full(r.value));
    now.textContent = nowText(r);
    if (shown === (r.code?.key ?? '-')) return;
    shown = r.code?.key ?? '-';
    status.replaceChildren(badge(r.code));
  } };
});

function change(e) {
  const c = codeOf(e);
  const ago = h('span', { class: 'n' });
  const li = h('li', { 'data-c': c.c }, icon(c.icon), h('p', {}, h('strong', {}, e.handle), ` ${say(e)}`), ago);
  li.update = () => (ago.textContent = relTime(e.at_ms));
  return li;
}

const top = h('ol', { class: 'ranks', 'aria-label': 'Top six' });
const rest = h('ol', { class: 'ranks rest', start: String(TOP + 1), 'aria-label': 'Everyone else' });
const restBox = h('details', { class: 'deep others' }, h('summary', {}, h('h2', {}, 'Everyone else'), sign()), h('div', { class: 'x' }, rest));
const changes = h('ol', { class: 'changes', 'aria-label': 'Latest code changes' });
const sums = h('p', { class: 'sums' });
const tracks = [h('span', { class: 'track' }), h('span', { class: 'track', 'aria-hidden': 'true' })];
const strip = h('div', { class: 'marquee' }, h('div', { class: 'belt' }, ...tracks));
const pause = h('button', { class: 'icon-btn', type: 'button', 'aria-label': 'Pause the ticker', onclick: () => {
  const stopped = strip.toggleAttribute('data-paused');
  pause.replaceChildren(icon(stopped ? 'play' : 'pause'));
  pause.setAttribute('aria-label', stopped ? 'Play the ticker' : 'Pause the ticker');
} }, icon('pause'));
const full = h('button', { class: 'icon-btn full', type: 'button', 'aria-label': 'Full screen', onclick: () => (document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen()) }, icon('expand'));

const shell = h('div', { class: 'screen' },
  h('div', { class: 'head' }, h('h1', {}, 'Token leaderboard'), h('div', { class: 'side' }, liveState(store), controls(store), full)),
  h('div', { class: 'cols' }, h('div', {}, boardNote(store), top), h('section', { 'aria-labelledby': 'c-h' }, h('h2', { id: 'c-h' }, 'Code changes'), sums, changes)));
page('v-wall', shell, h('div', { class: 'ticker' }, strip, pause), restBox, deepStats());

store.subscribe((s) => {
  keyed(top, s.rows.slice(0, TOP), (r) => r.handle, create);
  keyed(rest, s.rows.slice(TOP), (r) => r.handle, create);
  restBox.hidden = s.rows.length <= TOP;
  if (!s.live) return;
  const code = s.log.filter(isCode).slice(0, 8);
  keyed(changes, code, (e) => e.key, change);
  const t = codeTotals(s);
  sums.textContent = code.length ? `${plural(t.commits, 'commit')}, ${plural(t.pr_opened, 'pull request')} opened, ${t.pr_merged} merged in ${span(s)}` : 'No recent code changes.';
  const text = s.live.users.map((u) => `${u.handle} +${compact(u.recent)} on ${u.model ?? 'unknown model'}`);
  const line = (text.length ? text : ['Nobody has used an agent in the last 15 minutes']).join('     ');
  for (const el of tracks) if (el.textContent !== line) el.textContent = line;
});
store.start();
