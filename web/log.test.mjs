// node web/log.test.mjs
import assert from 'node:assert/strict';
import { arrivals, coverage, growth, mergeLog, minutesCovered, overtakes } from './kit/log.js';

/* the log keeps repeats apart, updates a growing minute, and never double counts a poll */
const log = new Map();
const push = { handle: 'ada', kind: 'github', what: 'push', at_ms: 60_000, delta: 2 };
mergeLog(log, [push, push, { handle: 'ada', kind: 'tokens', model: 'm', at_ms: 60_000, tokens: 5 }]);
const merged = mergeLog(log, [push, push, { handle: 'ada', kind: 'tokens', model: 'm', at_ms: 60_000, tokens: 9 }]);
assert.equal(merged.length, 3);
assert.equal(merged.find((e) => e.kind === 'tokens').tokens, 9);

/* overlapping polls extend coverage, a gap resets it, and it never exceeds the 15 minute window */
const M = 60_000;
let c = coverage(null, 96 * M, 100 * M);
assert.equal(minutesCovered(c), 4);
c = coverage(c, 99 * M, 103 * M);
assert.equal(minutesCovered(c), 7);
assert.equal(minutesCovered(coverage(c, 120 * M, 125 * M)), 5);
assert.equal(minutesCovered(coverage(null, 10 * M, 100 * M)), 15);

/* the feed shows the backlog at once, then new events in the order they arrived */
const ev = (key, at_ms) => ({ key, at_ms });
const known = new Set();
assert.deepEqual(arrivals(known, [ev('b', 2), ev('a', 1)]), ['a', 'b']);
assert.deepEqual(arrivals(known, [ev('d', 4), ev('b', 2), ev('c', 1), ev('a', 1)]), ['c', 'd']);
assert.deepEqual(arrivals(known, [ev('d', 4)]), []);
/* only growth of a known minute counts, never its first sighting */
const amounts = new Map();
const used = (key, tokens) => ({ key, kind: 'tokens', tokens });
assert.deepEqual(growth(amounts, [used('a', 5)]), []);
assert.deepEqual(growth(amounts, [used('a', 9), used('b', 3), { key: 'c', kind: 'github' }]).map((g) => [g.event.key, g.amount]), [['a', 4]]);
assert.deepEqual(growth(amounts, [used('a', 9)]), []);

/* an overtake needs someone who was ahead and is now behind */
const rows = (...names) => names.map((handle) => ({ handle }));
assert.deepEqual(overtakes(['a', 'b', 'c'], rows('b', 'a', 'c')), [{ handle: 'b', passed: 'a', rank: 1 }]);
assert.deepEqual(overtakes(['a', 'b', 'c'], rows('b', 'c')), [], 'a left the list');
assert.deepEqual(overtakes(['a', 'b'], rows('new', 'a', 'b')), []);
assert.deepEqual(overtakes(['a', 'b', 'c'], rows('c', 'a', 'b')).map((o) => o.handle), ['c']);
console.log('log tests passed');
