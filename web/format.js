const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const UNITS = [
  [1e9, 'B'],
  [1e6, 'M'],
  [1e3, 'K'],
];

export function compact(n) {
  n = Number(n) || 0;
  if (n < 1000) return String(Math.round(n));
  for (let i = 0; i < UNITS.length; i++) {
    const [size, suffix] = UNITS[i];
    if (n < size) continue;
    const x = n / size;
    let s = x >= 100 ? x.toFixed(0) : x >= 10 ? x.toFixed(1) : x.toFixed(2);
    if (Number(s) >= 1000 && i > 0) return compact(UNITS[i - 1][0]);
    if (s.includes('.')) s = s.replace(/\.?0+$/, '');
    return s + suffix;
  }
  return String(n);
}

export const exact = (n) => (Number(n) || 0).toLocaleString('en-US');

export function relTime(ms, now = Date.now()) {
  if (!ms) return 'never';
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 45) return 'just now';
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const hr = Math.round(m / 60);
  if (hr < 48) return `${hr} h ago`;
  return `${Math.round(hr / 24)} d ago`;
}

export const utcDay = (ms) => new Date(ms).toISOString().slice(0, 10);

export function dayLabel(day) {
  const [, m, d] = day.split('-');
  return `${MONTHS[Number(m) - 1]} ${Number(d)}`;
}

export function fmtUsd(v) {
  if (v > 0 && v < 0.01) return '<$0.01';
  return '$' + v.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
}

/** Seconds as a short span: `45 s`, `12 min`, `1 h 5 min`. */
export function duration(seconds) {
  const s = Math.max(0, Math.round(Number(seconds) || 0));
  if (s < 60) return `${s} s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min`;
  return m % 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : `${m / 60} h`;
}

export const AGENT_NAMES = { codex: 'Codex', 'claude-code': 'Claude Code', omp: 'OMP', pi: 'Pi' };
export const agentName = (slug) => AGENT_NAMES[slug] ?? slug;

export const rowTotal = (r) => (r.input || 0) + (r.output || 0) + (r.cache_read || 0) + (r.cache_write || 0);
