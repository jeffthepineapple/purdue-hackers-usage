import { api } from './api.js';
import { $, h } from './dom.js';
import { compact, exact, rowTotal } from './format.js';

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

const LEADERBOARD_REFRESH_MS = 5 * 60 * 1000;

/**
 * The public leaderboard panel. `myHandle()` is read on every render so the caller can change it
 * after the visitor saves settings, then call `refresh()`.
 */
export function createLeaderboard({ myHandle = () => null, onRanks } = {}) {
  let range = '30d';
  let seq = 0;
  const stat = (id, label) => h('div', {}, h('span', {}, label), h('strong', { id: `lb-${id}` }, '—'));
  const status = h('p', { class: 'fine', id: 'lb-status', role: 'status' }, 'Loading leaderboard…');
  const rows = h('tbody', { id: 'lb-rows' });
  const ranges = h('div', { class: 'seg-group', role: 'group', 'aria-label': 'Leaderboard range' },
    ...[['7d', '7d'], ['30d', '30d'], ['all', 'All']].map(([value, text]) =>
      h('button', { type: 'button', 'data-range': value, 'aria-pressed': String(value === range) }, text)),
  );
  const el = h(
    'section',
    { id: 'leaderboard', class: 'panel leaderboard', 'aria-labelledby': 'lb-h' },
    h('div', { class: 'panel-head' }, h('div', {}, h('h2', { id: 'lb-h' }, 'Leaderboard'), status), ranges),
    h('div', { class: 'leaderboard-stats', 'aria-label': 'Leaderboard totals' },
      stat('participants', 'Ranked participants'), stat('total', 'Ranked tokens'), stat('input', 'Input tokens'), stat('output', 'Output tokens')),
    h('div', { class: 'leaderboard-subhead' }, h('span', {}, 'Public rankings'), h('span', {}, 'Refreshes every 5 minutes')),
    h('div', { class: 'scroll', tabindex: '0', role: 'region', 'aria-label': 'Leaderboard table' },
      h('table', {},
        h('thead', {}, h('tr', {}, h('th', { scope: 'col', class: 'num' }, '#'), h('th', { scope: 'col' }, 'Handle'),
          h('th', { scope: 'col', class: 'num' }, 'Total'), h('th', { scope: 'col', class: 'num' }, 'Input'), h('th', { scope: 'col', class: 'num' }, 'Output'))),
        rows)),
    h('p', { class: 'fine' }, 'Top 100 opted-in participants. Counts are self-reported and not verified. Totals include input, output, and cache tokens.'),
  );

  async function refresh() {
    const mine = ++seq;
    status.textContent = 'Updating leaderboard…';
    try {
      const { entries } = await api(`/api/leaderboard?range=${range}`);
      if (mine !== seq) return;
      const sums = entries.reduce((s, e) => ({ total: s.total + e.total, input: s.input + e.input, output: s.output + e.output }), { total: 0, input: 0, output: 0 });
      for (const [id, value] of Object.entries({ participants: entries.length, ...sums })) {
        const cell = $(`#lb-${id}`, el);
        cell.textContent = compact(value);
        cell.title = exact(value);
      }
      status.textContent = `Updated ${new Date().toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}`;
      const me = myHandle();
      rows.replaceChildren(
        ...(entries.length
          ? entries.map((e, i) =>
              h('tr', { class: me === e.handle ? 'me' : null },
                h('td', { class: 'num' }, String(i + 1)),
                h('td', {}, e.handle, me === e.handle ? ' (you)' : ''),
                h('td', { class: 'num', title: exact(e.total) }, compact(e.total)),
                h('td', { class: 'num', title: exact(e.input) }, compact(e.input)),
                h('td', { class: 'num', title: exact(e.output) }, compact(e.output))))
          : [h('tr', {}, h('td', { colspan: 5, class: 'unknown' }, 'No public entries in this range.'))]),
      );
      onRanks?.(entries, range);
    } catch {
      if (mine !== seq) return;
      status.textContent = 'Could not load the leaderboard. It will retry automatically.';
      for (const id of ['participants', 'total', 'input', 'output']) {
        const cell = $(`#lb-${id}`, el);
        cell.textContent = '—';
        cell.removeAttribute('title');
      }
      rows.replaceChildren(h('tr', {}, h('td', { colspan: 5, class: 'unknown' }, 'Leaderboard unavailable.')));
    }
  }

  ranges.addEventListener('click', (e) => {
    const b = e.target.closest('button[data-range]');
    if (!b || b.dataset.range === range) return;
    range = b.dataset.range;
    for (const x of ranges.querySelectorAll('button')) x.setAttribute('aria-pressed', String(x === b));
    refresh();
  });
  setInterval(() => document.visibilityState === 'visible' && refresh(), LEADERBOARD_REFRESH_MS);
  return { el, refresh };
}
