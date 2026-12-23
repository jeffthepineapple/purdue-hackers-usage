import assert from 'node:assert/strict';
import test from 'node:test';
import { BADGES, collection, family } from './badges.js';

test('a family is one badge at the level reached, aimed at the next', () => {
  const [b, ...rest] = collection([{ id: 'streak', value: 8, tiers: [3, 7, 30, 100], level: 2 }]);
  assert.equal(rest.length, 0);
  assert.equal(b.title, 'HR Is Concerned');
  assert.equal(b.id, 'streak-2');
  assert.equal(family(b.id), 'streak');
  assert.equal(b.have, '8 of 30');
  assert.deepEqual(b.steps.map((s) => s.won), [true, true, false, false]);
  assert.equal(b.steps[2].progress, 8 / 30);
  assert.equal(b.steps[3].progress, 0);
});

test('locked and maxed badges', () => {
  const [none] = collection([{ id: 'models', value: 1, tiers: [3, 5], level: 0 }]);
  assert.deepEqual([none.earned, none.title, none.id], [false, 'Commitment Issues', 'models-1']);
  const [full] = collection([{ id: 'agents', value: 9, tiers: [2, 3, 4], level: 3 }]);
  assert.deepEqual([full.maxed, full.title, full.have], [true, 'Meat Proxy', '9']);
});

test('a hidden value shows no progress', () => {
  const [b] = collection([{ id: 'streak', value: null, tiers: [3, 7, 30, 100], level: 1 }]);
  assert.equal(b.earned, true);
  assert.equal(b.have, '');
});

test('a family this page does not know is skipped', () => {
  assert.deepEqual(collection([{ id: 'future', value: 1, tiers: [1], level: 1 }]), []);
});

test('every level of every badge has its own art', () => {
  const all = Object.keys(BADGES).flatMap((id) => {
    const tiers = id === 'agents' ? [1, 2, 3] : [1, 2, 3, 4];
    return tiers.flatMap((level) => collection([{ id, value: 0, tiers, level }]));
  });
  assert.ok(all.every((b) => b.path));
  assert.equal(new Set(all.map((b) => b.path)).size, all.length);
  assert.equal(new Set(all.map((b) => b.title)).size, Object.keys(BADGES).length);
});
