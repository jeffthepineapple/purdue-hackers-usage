import { rowTotal, utcDay } from './format.js';

const DAY = 86_400_000;

/** Consecutive UTC days with at least one request. The current streak survives until today ends. */
export function streaks(days, now = Date.now()) {
  const active = new Set(days.filter((d) => (d.requests || 0) > 0).map((d) => d.day));
  let current = 0;
  let t = Date.parse(utcDay(now));
  if (!active.has(utcDay(t))) t -= DAY;
  while (active.has(utcDay(t))) {
    current++;
    t -= DAY;
  }
  let longest = 0;
  let run = 0;
  let prev = null;
  for (const day of [...active].sort()) {
    run = prev !== null && Date.parse(day) - prev === DAY ? run + 1 : 1;
    longest = Math.max(longest, run);
    prev = Date.parse(day);
  }
  return { current, longest };
}

/** Tokens in the last 7 UTC days against the 7 before, and the relative change (null with no baseline). */
export function weekOverWeek(days, now = Date.now()) {
  const today = Date.parse(utcDay(now));
  const sum = (from, to) =>
    days.reduce((s, d) => {
      const t = Date.parse(d.day);
      return t >= from && t <= to ? s + rowTotal(d) : s;
    }, 0);
  const thisWeek = sum(today - 6 * DAY, today);
  const lastWeek = sum(today - 13 * DAY, today - 7 * DAY);
  return { thisWeek, lastWeek, change: lastWeek ? (thisWeek - lastWeek) / lastWeek : null };
}

/** Share of prompt-side tokens served from cache, or null when there are none. */
export function cacheHitRatio(totals) {
  const prompt = (totals.input || 0) + (totals.cache_read || 0) + (totals.cache_write || 0);
  return prompt ? (totals.cache_read || 0) / prompt : null;
}

/** UTC hour-of-day rows moved into local hours. The offset is today's, so it is approximate across DST. */
export function localHours(byHour, offsetMinutes = new Date().getTimezoneOffset()) {
  const out = Array.from({ length: 24 }, (_, hour) => ({ hour, requests: 0 }));
  const shift = Math.round(-offsetMinutes / 60);
  for (const r of byHour ?? []) out[(((r.hour + shift) % 24) + 24) % 24].requests += r.requests || 0;
  return out;
}

export const hourLabel = (hour) => new Date(2000, 0, 1, hour).toLocaleTimeString([], { hour: 'numeric' });
