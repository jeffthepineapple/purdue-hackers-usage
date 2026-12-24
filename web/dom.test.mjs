import test from 'node:test';
import assert from 'node:assert/strict';
import { h } from './dom.js';

test('children nested in lists are added as elements, not text', () => {
  globalThis.document = { createElement: () => ({ kids: [], append(...kids) { this.kids.push(...kids); } }) };
  const [a, b, c] = [h('i'), h('i'), h('i')];
  assert.deepEqual(h('div', {}, [a, [b, [c, null, false]]]).kids, [a, b, c]);
});
