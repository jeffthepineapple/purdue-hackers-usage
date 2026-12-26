// Shared by every variant: the live store, keyed lists, and the Purdue Hackers components as DOM builders.
import { api } from '/api.js';
import { renderChart, SERIES } from '/chart.js';
import { h } from '/dom.js';
import { compact, dayLabel, duration, exact, relTime, rowTotal } from '/format.js';
import { heatReadout, renderHeatmap } from '/heatmap.js';
import { cacheHitRatio } from '/insights.js';
import { icons } from './icons.js';
import { coverage, mergeLog } from './log.js';

export { compact, duration, exact, h, relTime };

const LIVE_MS = 5_000;
const BOARD_MS = 10_000;
const TIME = new Intl.DateTimeFormat([], { hour: 'numeric', minute: '2-digit' });
export const clock = (ms) => TIME.format(ms);
export const upper = (t) => t[0].toUpperCase() + t.slice(1);
export const reduced = matchMedia('(prefers-reduced-motion: reduce)');

/* ---------- vocabulary ---------- */

export const plural = (n, one, many = `${one}s`) => `${exact(n)} ${n === 1 ? one : many}`;
/** Every kind of code change phtt-server reports. Repo names and diffs never leave the server. */
export const CODE = {
  push: { icon: 'arrow-up', c: 'lime', label: 'Pushed', say: (n) => `pushed ${plural(n, 'commit')}` },
  pr_opened: { icon: 'branch', c: 'blue', label: 'PR open', say: () => 'opened a pull request' },
  pr_merged: { icon: 'merge', c: 'purple', label: 'Merged', say: () => 'merged a pull request' },
  review: { icon: 'eye', c: 'yellow', label: 'Reviewed', say: () => 'reviewed a pull request' },
  issue: { icon: 'info-circle', c: 'orange', label: 'Issue', say: () => 'opened an issue' },
  comment: { icon: 'comment', c: 'outline', label: 'Commented', say: () => 'commented on GitHub' },
  release: { icon: 'flag', c: 'pink', label: 'Released', say: () => 'published a release' },
  repo: { icon: 'plus', c: 'teal', label: 'New repo', say: () => 'created a repo' },
};
export const codeOf = (e) => CODE[e.what] ?? CODE.push;
export const isCode = (e) => e.kind === 'github';
export function say(e) {
  if (isCode(e)) return codeOf(e).say(e.delta || 1);
  if (e.kind === 'wakatime') return `coded for ${duration(e.delta)}`;
  return `used ${compact(e.tokens)} tokens on ${e.model ?? 'an unknown model'}`;
}

export const METRICS = {
  tokens: { key: 'total', label: 'Tokens', show: compact, full: (n) => `${exact(n)} tokens` },
  commits: { key: 'commits', label: 'Commits', show: exact, full: (n) => plural(n, 'commit') },
  coding: { key: 'coding_s', label: 'Coding time', show: (s) => (s >= 36_000 ? `${Math.round(s / 3600)} h` : duration(s)), full: duration },
};

/* ---------- store ---------- */

/** One row per member seen by any ranking, ordered by `by`, with the live and code state folded in. */
export function buildRows(lists, by, live, log, range) {
  const key = METRICS[by].key;
  const all = new Map(lists.flat().map((e) => [e.handle, e]));
  const rows = [...all.values()].filter((e) => e[key] > 0).sort((a, b) => b[key] - a[key] || (a.handle < b.handle ? -1 : 1));
  const sum = rows.reduce((s, e) => s + e[key], 0) || 1;
  return rows.map((e, i) => {
    const events = log.filter((x) => x.handle === e.handle);
    return { ...e, rank: i + 1, by, range, value: e[key], share: e[key] / sum, ofTop: e[key] / rows[0][key], ahead: rows[i - 1] ?? null,
      gap: i ? rows[i - 1][key] - e[key] : 0, live: live?.users.find((u) => u.handle === e.handle) ?? null, events, code: events.find(isCode) ?? null };
  });
}

export function createStore() {
  const s = { range: '30d', by: 'tokens', rows: [], live: null, log: [], cover: null, state: 'connecting', failed: false };
  const log = new Map();
  const subs = [];
  let lists = [];
  let seq = 0;
  const emit = () => {
    s.rows = buildRows(lists, s.by, s.live, s.log, s.shown);
    for (const fn of subs) fn(s);
  };
  async function pollLive() {
    try {
      s.live = await api('/api/public/live');
      s.live.now_ms ??= Date.now();
      s.log = mergeLog(log, s.live.feed);
      s.cover = coverage(s.cover, s.live.feed_from_ms, s.live.now_ms);
      s.state = 'live';
    } catch {
      s.state = 'offline';
    }
    emit();
  }
  async function pollBoard() {
    const mine = ++seq;
    try {
      // Each ranking omits members with a zero in that column, so take all three.
      const next = await Promise.all(Object.keys(METRICS).map((by) => api(`/api/leaderboard?range=${s.range}&by=${by}`)));
      if (mine !== seq) return;
      lists = next.map((b) => b.entries);
      s.shown = s.range;
      s.failed = false;
      s.loaded = true;
    } catch {
      if (mine !== seq) return;
      s.failed = true;
    }
    emit();
  }
  return {
    s,
    subscribe: (fn) => subs.push(fn),
    setBy: (by) => ((s.by = by), emit()),
    setRange: (range) => ((s.range = range), pollBoard()),
    start() {
      const all = () => document.visibilityState === 'visible' && (pollLive(), pollBoard());
      all();
      setInterval(() => document.visibilityState === 'visible' && pollLive(), LIVE_MS);
      setInterval(() => document.visibilityState === 'visible' && pollBoard(), BOARD_MS);
      document.addEventListener('visibilitychange', all);
    },
  };
}


/* ---------- DOM ---------- */

/**
 * Reconciles `host` with `items` by key: elements persist, so open rows, focus and scroll survive a poll.
 * `create(item)` returns an element with `update(item, index)`. Moved rows slide, new rows fade in.
 */
export function keyed(host, items, key, create, duration = 280) {
  const old = host._keyed ?? new Map();
  const animate = old.size > 0 && !reduced.matches && document.visibilityState === 'visible';
  const before = animate ? new Map([...old.values()].map((el) => [el, el.getBoundingClientRect().top])) : null;
  const focus = host.contains(document.activeElement) ? document.activeElement : null;
  const next = new Map();
  const fresh = [];
  for (const [i, item] of items.entries()) {
    const k = key(item);
    let el = old.get(k);
    if (!el) fresh.push((el = create(item)));
    el.update?.(item, i);
    next.set(k, el);
  }
  for (const [k, el] of old) if (!next.has(k)) el.remove();
  [...next.values()].forEach((el, i) => host.children[i] !== el && host.insertBefore(el, host.children[i] ?? null));
  host._keyed = next;
  if (focus && focus !== document.activeElement && focus.isConnected) focus.focus({ preventScroll: true });
  if (!animate) return;
  const opts = { duration, easing: 'cubic-bezier(0.2, 0, 0, 1)' };
  for (const [el, top] of before) {
    const dy = el.isConnected ? top - el.getBoundingClientRect().top : 0;
    if (Math.abs(dy) > 1) el.animate([{ transform: `translateY(${dy}px)`, zIndex: dy > 0 ? 2 : 0 }, { transform: 'none', zIndex: dy > 0 ? 2 : 0 }], opts); // climbers pass in front
  }
  for (const el of fresh) el.animate([{ opacity: 0 }, { opacity: 1 }], opts);
}

/** Sets text, and flashes the element when a shown value changes. */
export function put(el, text, title) {
  if (title) el.title = title;
  if (el.textContent === text) return;
  const had = el.textContent !== '';
  el.textContent = text;
  if (!had) return;
  el.classList.remove('tick');
  void el.offsetWidth;
  el.classList.add('tick');
}

export function icon(name, cls = '') {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  for (const [k, v] of Object.entries({ viewBox: '0 0 24 24', fill: 'currentColor', class: `icon ${cls}`, 'aria-hidden': 'true', 'shape-rendering': 'crispEdges' })) svg.setAttribute(k, v);
  svg.innerHTML = icons[name]; // constant markup from icons.js
  return svg;
}

export function badge(e) {
  if (!e) return h('span', { class: 'badge', 'data-c': 'none' }, 'No recent changes');
  const c = codeOf(e);
  return h('span', { class: 'badge', 'data-c': c.c, title: `${say(e)}, ${relTime(e.at_ms)}` }, icon(c.icon), e.what === 'push' && e.delta > 1 ? `${c.label} ${e.delta}` : c.label);
}

export function toggle(label, options, value, onChange) {
  const el = h('div', { class: 'toggle', role: 'group', 'aria-label': label },
    ...options.map(([v, text], i) => h('button', { type: 'button', 'aria-pressed': String(v === value), onclick: (ev) => {
      for (const b of el.children) b.setAttribute('aria-pressed', String(b === ev.currentTarget));
      el.style.setProperty('--index', i);
      onChange(v);
    } }, text)));
  el.style.setProperty('--count', options.length);
  el.style.setProperty('--index', options.findIndex(([v]) => v === value));
  return el;
}
export const controls = (store) => h('div', { class: 'controls' },
  toggle('Rank by', [['tokens', 'Tokens'], ['commits', 'Commits'], ['coding', 'Coding']], store.s.by, store.setBy),
  toggle('Range', [['7d', '7 days'], ['30d', '30 days'], ['all', 'All']], store.s.range, store.setRange));

export function liveState(store) {
  const el = h('p', { class: 'state', role: 'status', 'data-state': 'connecting' }, 'Connecting');
  store.subscribe((s) => {
    if (el.dataset.state === s.state) return;
    el.dataset.state = s.state;
    el.textContent = { live: 'Live', offline: 'Offline, retrying' }[s.state];
  });
  return el;
}

const KINDS = SERIES.map(([k, label]) => [k, label]);

const DAYS = { '7d': 7, '30d': 30 }; // "all" has no fixed length, so it gets no daily average
const gap = (r) => (!r.ahead ? 'In first place' : r.gap ? `${METRICS[r.by].show(r.gap)} to ${r.ahead.handle}` : `Tied with ${r.ahead.handle}`);
const share = (r) => `${(r.share * 100).toFixed(1)}%`;
const coded = (r) => (r.coding_s ? duration(r.coding_s) : 'Not tracked');
const perHour = (n, r, show) => (r.coding_s ? show(n / (r.coding_s / 3600)) : 'Not tracked');
const tenth = (n) => exact(Math.round(n * 10) / 10);

/* What an open row says depends on what the board is ranked by: [label, value] pairs, and which events count. */
const VIEWS = {
  commits: {
    events: isCode,
    groups: [
      ['Commits', [
        ['Commits', (r) => exact(r.commits)],
        ['Per day', (r) => DAYS[r.range] && tenth(r.commits / DAYS[r.range])],
        ['Share of the board', share],
        ['Behind next rank', gap]]],
      ['Alongside', [
        ['Coding time', coded],
        ['Commits per coding hour', (r) => perHour(r.commits, r, tenth)],
        ['Tokens', (r) => compact(r.total)],
        ['Tokens per commit', (r) => (r.commits ? compact(r.total / r.commits) : 'No commits')]]],
    ],
  },
  coding: {
    events: (e) => e.kind !== 'tokens',
    groups: [
      ['Coding time', [
        ['Coding time', coded],
        ['Per day', (r) => DAYS[r.range] && duration(Math.round(r.coding_s / DAYS[r.range]))],
        ['Share of the board', share],
        ['Behind next rank', gap]]],
      ['Alongside', [
        ['Commits', (r) => exact(r.commits)],
        ['Commits per coding hour', (r) => perHour(r.commits, r, tenth)],
        ['Tokens', (r) => compact(r.total)],
        ['Tokens per coding hour', (r) => perHour(r.total, r, compact)]]],
    ],
  },
};

/** The token split and ratios. */
function tokenView() {
  const bar = h('div', { class: 'split', 'aria-hidden': 'true' }, ...KINDS.map(([k]) => h('i', { class: `k-${k}` })));
  const cells = {};
  const fact = (key, label, swatch) => h('div', {}, swatch && h('i', { class: swatch, 'aria-hidden': 'true' }), h('dt', {}, label), (cells[key] = h('dd', { class: 'n' })));
  const sections = [
    h('section', {}, h('h3', {}, 'Token split'), bar, h('dl', { class: 'facts' }, ...KINDS.map(([k, label]) => fact(k, label, `k-${k}`)))),
    h('section', {}, h('h3', {}, 'Ratios'), h('dl', { class: 'facts' },
      fact('recent', 'Last 15 minutes'), fact('hit', 'Cache hit rate'), fact('perCommit', 'Tokens per commit'), fact('perHour', 'Tokens per coding hour'), fact('commits', 'Commits'), fact('coding', 'Coding time'), fact('gap', 'Behind next rank')))];
  const update = (r) => {
    KINDS.forEach(([k], i) => {
      bar.children[i].style.setProperty('--v', (r[k] || 0) / (r.total || 1));
      put(cells[k], exact(r[k]));
    });
    put(cells.recent, r.live ? `${compact(r.live.recent)} tokens` : 'Idle');
    const hit = cacheHitRatio(r);
    put(cells.hit, hit == null ? 'No data' : `${(hit * 100).toFixed(1)}%`);
    put(cells.perCommit, r.commits ? compact(r.total / r.commits) : 'No commits');
    put(cells.perHour, perHour(r.total, r, compact));
    put(cells.commits, exact(r.commits));
    put(cells.coding, coded(r));
    put(cells.gap, gap(r));
  };
  return { sections, update, events: () => true };
}

function factView({ groups, events }) {
  const facts = [];
  const sections = groups.map(([title, rows]) => h('section', {}, h('h3', {}, title), h('dl', { class: 'facts' }, ...rows.map(([label, read]) => {
    const cell = h('dd', { class: 'n' });
    const line = h('div', {}, h('dt', {}, label), cell);
    facts.push({ line, cell, read });
    return line;
  }))));
  const update = (r) => {
    for (const { line, cell, read } of facts) {
      const text = read(r);
      line.hidden = !text;
      if (text) put(cell, text);
    }
  };
  return { sections, update, events };
}

/** The hidden numbers for one member, for the ranking `by`, and their recent activity. */
export function detail(by) {
  const view = VIEWS[by] ? factView(VIEWS[by]) : tokenView();
  const recent = h('ul', { class: 'recent' });
  const el = h('div', { class: 'detail' }, ...view.sections, h('section', {}, h('h3', {}, 'Recent activity'), recent));
  el.by = by;
  el.update = (r) => {
    view.update(r);
    const events = r.events.filter(view.events).slice(0, 6);
    keyed(recent, events.length ? events : [{ key: 'none' }], (e) => e.key, (e) => {
      if (e.key === 'none') return h('li', {}, h('span', { class: 'n' }, 'Quiet'), h('span', {}, 'Nothing recent.'));
      const text = h('span', {});
      const li = h('li', {}, h('time', { class: 'n' }, clock(e.at_ms)), text);
      li.update = (x) => (text.textContent = say(x));
      return li;
    });
  };
  return el;
}

/** An expandable member row. `head()` returns the summary's children plus `update(row)`; the detail is built on first open. */
export function member(head, cls = '') {
  return () => {
    const parts = head();
    const summary = h('summary', {}, ...parts.nodes);
    const body = h('div', { class: 'x' });
    const box = h('details', {}, summary, body);
    const li = h('li', { class: `member ${cls}` }, box);
    let row;
    let inner;
    const fill = () => {
      if (inner?.by !== row.by) {
        inner?.remove();
        body.append((inner = detail(row.by)));
      }
      inner.update(row);
    };
    box.addEventListener('toggle', () => box.open && fill());
    li.update = (r) => {
      row = r;
      li.dataset.rank = r.rank;
      li.classList.toggle('on', !!r.live);
      parts.update(r, li);
      if (box.open) fill();
    };
    return li;
  };
}
export const sign = () => h('span', { class: 'sign', 'aria-hidden': 'true' });

/** Everyone's daily tokens, commit calendar and models. Nothing is fetched until it opens. */
export function deepStats() {
  const read = h('p', { class: 'read' });
  const chart = h('div', {});
  const heat = h('div', {});
  const heatRead = h('p', { class: 'read' });
  const models = h('ul', { class: 'models' });
  const error = h('p', { class: 'error', hidden: true }, 'Could not load the stats. They reload when this section is reopened.');
  const units = { github: (n) => plural(n, 'commit'), wakatime: duration };
  let series = 'github';
  let cache = true;
  let month;
  let activity;
  const drawChart = () => {
    if (!month || !chart.clientWidth) return;
    const total = (d) => `${dayLabel(d.day)}: ${KINDS.map(([k, l]) => `${l.toLowerCase()} ${compact(d[k])}`).join(', ')}`;
    read.textContent = `${exact(month.totals.requests)} requests from ${plural(month.participants, 'person', 'people')} in 30 days`;
    const rest = read.textContent;
    renderChart(chart, month.by_day, { showCache: cache, flashDay: null, onHover: (d) => (read.textContent = d ? total(d) : rest) });
  };
  const drawHeat = () => {
    if (!activity) return;
    const unit = units[series];
    const show = (c) => (heatRead.textContent = c ? heatReadout(c, unit) : `${unit(sum)} in the last year`);
    const sum = renderHeatmap(heat, activity[series].days, { describe: (n) => `${unit(n)} in the last year`, onHover: show });
    show(null);
  };
  async function load() {
    try {
      [month, activity] = await Promise.all([api('/api/public/summary?range=30d'), api('/api/public/activity')]);
      error.hidden = true;
      drawChart();
      drawHeat();
      const top = month.by_model.slice(0, 8);
      models.replaceChildren(...top.map((m) => {
        const bar = h('i');
        bar.style.setProperty('--w', `${(rowTotal(m) / rowTotal(top[0])) * 100}%`);
        return h('li', {}, h('span', {}, m.model ?? 'unknown model'), h('span', { class: 'n', title: `${exact(rowTotal(m))} tokens` }, compact(rowTotal(m))), bar);
      }));
    } catch {
      error.hidden = false;
    }
  }
  const el = h('details', { class: 'deep' }, h('summary', {}, h('h2', {}, 'All token stats'), sign()),
    h('div', { class: 'x' }, error,
      h('section', {}, h('div', { class: 'bar-head' }, h('h3', {}, 'Tokens per day, everyone'), toggle('Chart tokens', [['all', 'With cache'], ['fresh', 'Without cache']], 'all', (v) => ((cache = v === 'all'), drawChart()))), read, chart,
        h('ul', { class: 'key' }, ...KINDS.map(([k, l]) => h('li', {}, h('i', { class: `k-${k}` }), l)))),
      h('section', {}, h('div', { class: 'bar-head' }, h('h3', {}, 'Past year'), toggle('Calendar', [['github', 'Commits'], ['wakatime', 'Coding time']], 'github', (v) => ((series = v), drawHeat()))),
        h('div', { class: 'heat-scroll', tabindex: '0', role: 'region', 'aria-label': 'Activity calendar' }, heat), heatRead),
      h('section', {}, h('div', { class: 'bar-head' }, h('h3', {}, 'Models, last 30 days')), models)));
  el.addEventListener('toggle', () => el.open && load());
  setInterval(() => el.open && document.visibilityState === 'visible' && load(), 30_000);
  new ResizeObserver(drawChart).observe(chart);
  return el;
}

/** Board-level message for loading, empty and failed states. */
export function boardNote(store) {
  const el = h('p', { class: 'note', role: 'status' });
  store.subscribe((s) => {
    const text = s.failed ? 'Could not load the leaderboard. Retrying every 10 seconds.' : s.loaded ? (s.rows.length ? '' : 'Nobody has numbers here in this range yet.') : 'Loading the leaderboard';
    if (el.textContent !== text) el.textContent = text;
    el.hidden = !text;
  });
  return el;
}

/** Nav, main and footer around a variant. */
export function page(cls, ...kids) {
  const glider = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  glider.setAttribute('viewBox', '0 0 3 3');
  glider.setAttribute('aria-hidden', 'true');
  glider.innerHTML = '<path fill="currentColor" shape-rendering="crispEdges" d="M1 0h1v2H1zM2 1h1v2H2zM0 2h1v1H0z"/>';
  document.body.classList.add(cls);
  document.body.append(
    h('a', { class: 'skip', href: '#main' }, 'Skip to content'),
    h('header', { class: 'nav' }, h('div', { class: 'wrap' },
      h('a', { class: 'home', href: '/', 'aria-label': 'Token Tracker home' }, glider, h('span', {}, 'Token Tracker')),
      h('a', { class: 'to', href: '/install' }, 'Install'), h('a', { class: 'to', href: '/me' }, 'Dashboard'),
      h('button', { id: 'theme-toggle', class: 'icon-btn', type: 'button', 'aria-label': 'Switch theme' }, icon('sun', 'i-sun'), icon('moon', 'i-moon')))),
    h('main', { id: 'main', class: 'wrap', tabindex: '-1' }, ...kids),
    h('footer', { class: 'wrap foot' }, h('p', {}, 'Opted-in members only. Counts are self-reported. Unofficial, not affiliated with Purdue Hackers. ',
      h('a', { href: 'https://github.com/jeffthepineapple/purdue-hackers-usage' }, 'Source'), '. Icons: ', h('a', { href: 'https://pixeliconlibrary.com' }, 'HackerNoon Pixel Icon Library'), ', CC BY 4.0.')));
}
