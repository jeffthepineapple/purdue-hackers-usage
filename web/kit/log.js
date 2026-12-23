// Pure session-log logic, tested in ../log.test.mjs.
export const MINUTE = 60_000;
export const WINDOW = 15 * MINUTE;
const LOG_MAX = 900;

/** Merges a feed poll into the session log. The feed has no ids, so repeats within a minute are numbered. */
export function mergeLog(log, feed) {
  const seen = new Map();
  for (const e of feed) {
    const base = [e.handle, e.kind, e.at_ms, e.model ?? e.what ?? ''].join('|');
    const n = seen.get(base) ?? 0;
    seen.set(base, n + 1);
    log.set(`${base}|${n}`, { ...e, key: `${base}|${n}` });
  }
  const sorted = [...log.values()].sort((a, b) => b.at_ms - a.at_ms || (a.key < b.key ? -1 : 1));
  for (const e of sorted.splice(LOG_MAX)) log.delete(e.key);
  return sorted;
}

/**
 * How far back the log is complete. `reach` is the server's `feed_from_ms`; overlapping polls extend it.
 * `prev` is `{from, now}` from the last poll, or null.
 */
export function coverage(prev, reach, now) {
  const start = now - WINDOW;
  const from = prev && reach <= prev.now ? Math.min(prev.from, reach) : reach;
  return { from: Math.max(from, start), now };
}
export const minutesCovered = (c) => (c ? Math.min(15, Math.max(1, Math.round((c.now - c.from) / MINUTE))) : 15);

/** Keys in `log` (newest first) not seen before, oldest first. Marks them as seen. */
export function arrivals(known, log) {
  const fresh = log.filter((e) => !known.has(e.key)).map((e) => e.key).reverse();
  for (const key of fresh) known.add(key);
  return fresh;
}

/** Token events that grew since the last call, as `{event, amount}`. New events are remembered, not reported. */
export function growth(amounts, log) {
  const grown = [];
  for (const e of log) {
    if (e.kind !== 'tokens') continue;
    const before = amounts.get(e.key);
    if (before !== undefined && e.tokens > before) grown.push({ event: e, amount: e.tokens - before });
    amounts.set(e.key, e.tokens);
  }
  return grown;
}

/** Who moved up since `before` (handles in rank order), best new rank first: `{handle, passed, rank}`. */
export function overtakes(before, rows) {
  const old = new Map(before.map((handle, i) => [handle, i]));
  return rows.flatMap((r, i) => {
    const was = old.get(r.handle);
    if (was === undefined || was <= i) return [];
    // Someone who was above and is now below. Without one, the people above just left the list.
    const passed = rows.slice(i + 1).find((x) => (old.get(x.handle) ?? Infinity) < was);
    return passed ? [{ handle: r.handle, passed: passed.handle, rank: i + 1 }] : [];
  });
}
