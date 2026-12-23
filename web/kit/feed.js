import { codeOf, codeTotals, compact, duration, h, icon, isCode, keyed, plural, relTime, say, span, toggle } from './kit.js';
import { linkProfile } from '/shell.js';
import { arrivals, growth } from './log.js';

const SHOWN = 80;
const DRIP_MS = 600;
const FILTERS = { all: () => true, code: isCode, use: (e) => !isCode(e) };

function entry(e, fresh, rows) {
  const c = isCode(e) ? codeOf(e) : { icon: e.kind === 'wakatime' ? 'clock' : 'bolt' };
  const what = h('span', {});
  const time = h('time', { class: 'n' });
  const name = h('a', {}, e.handle);
  const li = h('li', { class: [isCode(e) && 'code', fresh && 'new'].filter(Boolean).join(' ') }, icon(c.icon),
    h('p', {}, h('b', {}, name), ' ', what, e.model ? h('small', {}, e.model) : null), time);
  li.ages = () => (time.textContent = relTime(e.at_ms).replace(' ago', ''));
  // A minute of token use keeps growing until the minute ends.
  li.update = (x) => {
    linkProfile(name, rows().find((r) => r.handle === x.handle));
    what.textContent = x.kind === 'tokens' ? `used ${compact(x.tokens)} tokens` : x.kind === 'wakatime' ? `coded for ${duration(x.delta)}` : say(x);
    li.ages();
  };
  return li;
}

/**
 * Everything happening, newest arrival on top. Polls land in batches, so new events are let in one at a time.
 * `onEvent(event, amount)` runs as each one lands, and again when a minute of tokens grows.
 * Order is arrival, not event time: GitHub reports a push a minute or more late and it should still appear on top.
 */
export function liveFeed(store, onEvent = () => {}) {
  const list = h('ol', { 'aria-label': 'Live feed, newest first', tabindex: '0' });
  const waiting = h('span', { role: 'status' });
  const rate = h('p', { class: 'rate' });
  const none = h('p', { class: 'none', hidden: true }, 'Quiet right now. New activity shows up here.');
  const known = new Set();
  const amounts = new Map();
  const live = new Set(); // arrived after the first load
  let order = [];
  let queue = [];
  let paused = false;
  let filter = 'all';
  let started = false;

  function draw() {
    const events = new Map(store.s.log.map((e) => [e.key, e]));
    order = order.filter((k) => events.has(k));
    const shown = order.map((k) => events.get(k)).filter(FILTERS[filter]).slice(0, SHOWN);
    keyed(list, shown, (e) => e.key, (e) => entry(e, live.has(e.key), () => store.s.rows));
    none.hidden = !started || shown.length > 0;
    waiting.textContent = paused && queue.length ? `${queue.length} waiting` : '';
  }
  store.subscribe((s) => {
    if (!s.live) return;
    const next = arrivals(known, s.log);
    if (!started) order = next.reverse();
    else {
      for (const k of next) live.add(k);
      queue.push(...next);
      // Back from a hidden tab: catch up at once instead of replaying minutes of drip.
      if (!paused && queue.length > 12) order.unshift(...queue.splice(0, queue.length - 4).reverse());
    }
    started = true;
    const grown = growth(amounts, s.log);
    if (!paused) for (const { event, amount } of grown) if (!queue.includes(event.key)) onEvent(event, amount);
    const t = codeTotals(s);
    rate.textContent = `${compact(s.live.tokens_per_minute)} tokens a minute. ${plural(t.commits, 'commit')}, ${plural(t.pr_opened, 'pull request')} opened and ${t.pr_merged} merged in ${span(s)}.`;
    draw();
  });
  setInterval(() => {
    if (paused || !queue.length || document.visibilityState !== 'visible') return;
    const key = queue.shift();
    order.unshift(key);
    draw();
    const e = store.s.log.find((x) => x.key === key);
    if (e) onEvent(e, e.tokens);
  }, DRIP_MS);

  const pause = h('button', { class: 'icon-btn', type: 'button', 'aria-label': 'Pause the feed', onclick: () => {
    paused = !paused;
    pause.replaceChildren(icon(paused ? 'play' : 'pause'));
    pause.setAttribute('aria-label', paused ? 'Resume the feed' : 'Pause the feed');
    if (!paused) order.unshift(...queue.splice(0).reverse());
    draw();
  } }, icon('pause'));
  const el = h('section', { class: 'feed', 'aria-labelledby': 'feed-h' },
    h('header', {}, h('h2', { id: 'feed-h' }, 'Live feed'), h('div', { class: 'feed-tools' }, waiting, pause)),
    toggle('Show', [['all', 'Everything'], ['code', 'Code'], ['use', 'Usage']], filter, (v) => ((filter = v), draw())),
    rate, none, list);
  return { el, ages: () => { for (const li of list.children) li.ages(); } };
}
