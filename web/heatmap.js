import { h } from './dom.js';
import { dayLabel } from './format.js';

const DAY = 86_400_000;
const WEEKS = 53;
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

const utc = (ms) => new Date(ms).toISOString().slice(0, 10);

/** Intensity 0 to 4. Square-root scaling keeps one huge day from flattening the rest. */
export function level(value, max) {
  if (!value || !max) return 0;
  return Math.min(4, Math.max(1, Math.ceil(Math.sqrt(value / max) * 4)));
}

/**
 * Draws a GitHub-style calendar of the last 53 weeks into `host`, weeks as columns, Sunday first.
 * Hovering a day highlights its weekday row and week column and reports it through `onHover`.
 * `days` is `[{ day: 'YYYY-MM-DD', value }]`. Returns the total of the days shown.
 */
export function renderHeatmap(host, days, { describe, onHover }) {
  const values = new Map(days.map((d) => [d.day, d.value]));
  const today = Date.parse(utc(Date.now()));
  const start = today - ((new Date(today).getUTCDay() + (WEEKS - 1) * 7) * DAY);
  const cells = [];
  let max = 0;
  let total = 0;
  for (let w = 0; w < WEEKS; w++) {
    for (let d = 0; d < 7; d++) {
      const ms = start + (w * 7 + d) * DAY;
      if (ms > today) continue;
      const day = utc(ms);
      const value = values.get(day) ?? 0;
      max = Math.max(max, value);
      total += value;
      cells.push({ w, d, day, value });
    }
  }

  const months = h('div', { class: 'heat-months', 'aria-hidden': 'true' });
  let lastMonth = -1;
  for (let w = 0; w < WEEKS; w++) {
    const month = new Date(start + w * 7 * DAY).getUTCMonth();
    if (month === lastMonth) continue;
    lastMonth = month;
    const label = h('span', {}, MONTHS[month]);
    label.style.gridColumnStart = String(w + 1);
    months.append(label);
  }

  const grid = h('div', { class: 'heat-grid', 'aria-hidden': 'true' });
  const els = cells.map((c) => {
    const el = h('div', { class: 'cell', 'data-level': String(level(c.value, max)) });
    el.style.gridColumn = String(c.w + 1);
    el.style.gridRow = String(c.d + 1);
    grid.append(el);
    return el;
  });

  let hot = [];
  const clear = () => {
    for (const el of hot) el.classList.remove('cross', 'hot');
    hot = [];
    onHover(null);
  };
  grid.addEventListener('pointerover', (e) => {
    const i = els.indexOf(e.target);
    if (i < 0) return clear();
    clear();
    const c = cells[i];
    hot = els.filter((_, j) => cells[j].w === c.w || cells[j].d === c.d);
    for (const el of hot) el.classList.add('cross');
    els[i].classList.add('hot');
    hot.push(els[i]);
    onHover(c);
  });
  grid.addEventListener('pointerleave', clear);

  const weekdays = h('div', { class: 'heat-days', 'aria-hidden': 'true' }, h('span', {}, 'Mon'), h('span', {}, 'Wed'), h('span', {}, 'Fri'));
  const first = !host.firstChild;
  host.replaceChildren(
    h('div', { class: 'heat-frame', role: 'img', 'aria-label': describe(total, cells.length) }, months, weekdays, grid),
  );
  // The newest weeks matter most, so a narrow screen starts at the right edge.
  const scroller = host.parentElement;
  if (first && scroller) requestAnimationFrame(() => (scroller.scrollLeft = scroller.scrollWidth));
  return total;
}

export const heatReadout = (c, format) => (c ? `${dayLabel(c.day)}: ${format(c.value)}` : 'Hover a day.');
