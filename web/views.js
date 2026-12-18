import { api } from './api.js';
import { h } from './dom.js';
import { compact, duration, exact, rowTotal } from './format.js';
import { avatar } from './shell.js';

export const sortedByTotal = (rows) => [...rows].sort((a, b) => rowTotal(b) - rowTotal(a));

/** Horizontal meters for rows that carry token fields, largest first. */
export function renderBars(list, rows, label) {
  if (!rows?.length) {
    list.replaceChildren(h('li', {}, h('span', { class: 'empty' }, 'No data in this range.')));
    return;
  }
  const sorted = sortedByTotal(rows);
  const max = rowTotal(sorted[0]) || 1;
  list.replaceChildren(
    ...sorted.map((r) => {
      const total = rowTotal(r);
      const fill = h('span', { class: 'fill' });
      fill.style.setProperty('--w', `${Math.max(total ? 2 : 0, (total / max) * 100).toFixed(1)}%`);
      return h(
        'li',
        {},
        h('span', { class: 'name' }, label(r)),
        h('span', { class: 'val', title: `${exact(total)} tokens` }, compact(total)),
        h('span', { class: 'meter', 'aria-hidden': 'true' }, fill),
        h('span', { class: 'sub' }, `${exact(r.requests || 0)} ${r.requests === 1 ? 'request' : 'requests'}`),
      );
    }),
  );
}

const LEADERBOARD_REFRESH_MS = 10 * 1000;

/**
 * The public leaderboard: a podium for the top three, then a ranked table with share bars.
 * `myHandle()` marks the visitor and `isLive(handle)` marks members active right now. Both are
 * read on every render, so call `rerender()` when either changes and `refresh()` to refetch.
 */
export function createLeaderboard({ myHandle = () => null, isLive = () => false, onRanks } = {}) {
  let range = '30d';
  let by = 'tokens';
  let shown = 'tokens';
  let seq = 0;
  let entries = [];
  const status = h('p', { class: 'fine', id: 'lb-status', role: 'status' }, 'Loading…');
  const podium = h('ol', { class: 'podium', 'aria-label': 'Top three' });
  const rows = h('tbody', { id: 'lb-rows' });
  const unit = h('th', { scope: 'col', class: 'num' }, 'Tokens');
  const table = h('div', { class: 'scroll', tabindex: '0', role: 'region', 'aria-label': 'Leaderboard table' },
    h('table', {},
      h('thead', {}, h('tr', {}, h('th', { scope: 'col', class: 'num' }, '#'), h('th', { scope: 'col' }, 'Handle'),
        h('th', { scope: 'col', class: 'share-col' }, 'Share of top'), unit)),
      rows));
  const ranges = h('div', { class: 'seg-group', role: 'group', 'aria-label': 'Leaderboard range' },
    ...[['7d', '7d'], ['30d', '30d'], ['all', 'All']].map(([value, text]) =>
      h('button', { type: 'button', 'data-range': value, 'aria-pressed': String(value === range) }, text)),
  );
  const metrics = h('div', { class: 'seg-group', role: 'group', 'aria-label': 'Rank by' },
    ...[['tokens', 'Tokens'], ['coding', 'Coding'], ['commits', 'Commits']].map(([value, text]) =>
      h('button', { type: 'button', 'data-by': value, 'aria-pressed': String(value === by) }, text)),
  );
  const METRICS = {
    tokens: { key: 'total', label: 'Tokens', show: compact, full: (n) => `${exact(n)} tokens` },
    coding: { key: 'coding_s', label: 'Coding time', show: duration, full: duration },
    commits: { key: 'commits', label: 'Commits', show: compact, full: (n) => `${exact(n)} commits` },
  };
  const el = h(
    'section',
    { id: 'leaderboard', class: 'panel leaderboard', 'aria-labelledby': 'lb-h' },
    h('div', { class: 'panel-head' }, h('div', {}, h('h2', { id: 'lb-h' }, 'Leaderboard'), status), h('div', { class: 'lb-controls' }, metrics, ranges)),
    podium,
    table,
    h('p', { class: 'fine' }, 'Opted-in members only. Counts are self-reported.'),
  );

  const tag = (handle, picture) => [
    h('span', { class: 'avatar rank-avatar', 'aria-hidden': 'true' }, avatar(handle, picture)),
    handle,
    myHandle() === handle ? ' (you)' : '',
    isLive(handle) ? h('span', { class: 'sr-only' }, ' active now') : null,
  ];

  function render() {
    const me = myHandle();
    const m = METRICS[shown];
    unit.textContent = m.label;
    const max = entries[0]?.[m.key] || 1;
    podium.hidden = !entries.length;
    podium.replaceChildren(
      ...entries.slice(0, 3).map((e, i) =>
        h('li', { class: me === e.handle ? 'pod me' : 'pod', 'data-rank': String(i + 1) },
          h('span', { class: 'rank' }, `#${i + 1}`),
          h('strong', { class: 'name' }, ...tag(e.handle, e.picture)),
          h('span', { class: 'total', title: m.full(e[m.key]) }, m.show(e[m.key])))),
    );
    const rest = entries.slice(3);
    table.hidden = !rest.length;
    rows.replaceChildren(
      ...rest.map((e, i) => {
        const fill = h('i');
        fill.style.setProperty('--w', `${Math.max(2, (e[m.key] / max) * 100).toFixed(1)}%`);
        return h('tr', { class: me === e.handle ? 'me' : null },
          h('td', { class: 'num' }, String(i + 4)),
          h('td', {}, ...tag(e.handle, e.picture)),
          h('td', { class: 'share-col', 'aria-hidden': 'true' }, h('span', { class: 'share' }, fill)),
          h('td', { class: 'num', title: m.full(e[m.key]) }, m.show(e[m.key])));
      }),
    );
  }

  async function refresh() {
    const mine = ++seq;
    try {
      const body = await api(`/api/leaderboard?range=${range}&by=${by}`);
      if (mine !== seq) return;
      entries = body.entries;
      shown = by;
      status.textContent = entries.length ? `${entries.length} ranked by ${METRICS[by].label.toLowerCase()}, updated ${new Date().toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}` : by === 'tokens' ? 'Nobody has joined yet.' : `Nobody has ${by === 'coding' ? 'recorded coding time' : 'linked GitHub commits'} in this range yet.`;
      render();
      if (by === 'tokens') onRanks?.(entries, range);
    } catch {
      if (mine !== seq) return;
      status.textContent = 'Could not load the leaderboard. Retrying.';
    }
  }

  metrics.addEventListener('click', (e) => {
    const b = e.target.closest('button[data-by]');
    if (!b || b.dataset.by === by) return;
    by = b.dataset.by;
    for (const x of metrics.querySelectorAll('button')) x.setAttribute('aria-pressed', String(x === b));
    refresh();
  });
  ranges.addEventListener('click', (e) => {
    const b = e.target.closest('button[data-range]');
    if (!b || b.dataset.range === range) return;
    range = b.dataset.range;
    for (const x of ranges.querySelectorAll('button')) x.setAttribute('aria-pressed', String(x === b));
    refresh();
  });
  setInterval(() => document.visibilityState === 'visible' && refresh(), LEADERBOARD_REFRESH_MS);
  document.addEventListener('visibilitychange', () => document.visibilityState === 'visible' && refresh());
  return { el, refresh, rerender: render };
}
