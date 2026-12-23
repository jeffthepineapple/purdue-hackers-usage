import assert from 'node:assert/strict';
import test from 'node:test';
import { asSeen, move, withScheme } from './look.js';

const full = { sections: ['stats', 'badges'], rank: 1, totals: {}, badges: [{ id: 'streak', value: 8, tiers: [3], level: 1 }] };

test('the preview hides stats and badge progress together', () => {
  const p = asSeen(full, { sections: ['badges'] });
  assert.equal('rank' in p, false);
  assert.equal(p.badges[0].value, null);
  assert.equal(full.badges[0].value, 8);
  assert.equal('badges' in asSeen(full, { sections: ['stats'] }), false);
});

test('sections move one place and stop at the ends', () => {
  assert.deepEqual(move(['a', 'b', 'c'], 'c', -1), ['a', 'c', 'b']);
  assert.deepEqual(move(['a', 'b'], 'a', -1), ['a', 'b']);
});

test('a bare domain gets https and other schemes are left for the server to refuse', () => {
  assert.equal(withScheme('ada.dev'), 'https://ada.dev');
  assert.equal(withScheme(''), '');
  assert.equal(withScheme('javascript:x'), 'javascript:x');
});
