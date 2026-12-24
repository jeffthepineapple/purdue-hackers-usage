import { clock, codeOf, h, icon, isCode, say } from './kit.js';
import { MINUTE } from './log.js';

const MINUTES = 15;

/** What every track on a page shares: the clock, the tallest minute, and how far back the feed reaches. */
export const laneScale = (s) => ({ now: s.live?.now_ms ?? Date.now(), from: s.cover?.from ?? 0, peak: Math.max(1, ...s.log.map((e) => e.tokens || 0)) });

/** The last 15 minutes for one member, one cell a minute, newest on the right. `marks` adds an icon for code changes. */
export function lane({ marks = true } = {}) {
  const cells = Array.from({ length: MINUTES }, () => h('span', { class: 'min' }, h('i')));
  const el = h('span', { class: 'lane', 'aria-hidden': 'true' }, ...cells);
  el.update = (row, { now, from, peak }) => {
    const start = Math.floor(now / MINUTE) * MINUTE - (MINUTES - 1) * MINUTE;
    cells.forEach((cell, i) => {
      const at = start + i * MINUTE;
      const here = row.events.filter((e) => e.at_ms === at);
      const tokens = here.reduce((n, e) => n + (e.tokens || 0), 0);
      const code = marks && here.find(isCode);
      cell.firstChild.style.setProperty('--h', tokens ? Math.max(0.12, Math.sqrt(tokens / peak)) : 0);
      const id = code ? code.key : '';
      if (cell.dataset.code !== id) {
        cell.dataset.code = id;
        cell.querySelector('.mark')?.remove();
        if (code) cell.append(h('b', { class: 'mark', 'data-c': codeOf(code).c }, icon(codeOf(code).icon)));
      }
      cell.classList.toggle('na', at + MINUTE <= from);
      cell.title = here.length ? `${clock(at)}: ${here.map(say).join(', ')}` : '';
    });
  };
  return el;
}
