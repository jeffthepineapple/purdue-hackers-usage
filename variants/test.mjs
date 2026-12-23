// node variants/test.mjs
import assert from 'node:assert/strict';
import { squarify } from './squarify.js';

const items = [9.2, 4.1, 3.6, 2.4, 1.3, 0.98, 0.6].map((area) => ({ area }));
const total = items.reduce((s, i) => s + i.area, 0);
for (const [W, H] of [[1176, 600], [360, 640]]) {
  const out = squarify(items, W, H);
  assert.equal(out.length, items.length);
  for (const t of out) {
    assert.ok(Math.abs((t.w * t.h) / (W * H) - t.item.area / total) < 1e-9, 'area matches share');
    assert.ok(t.x > -1e-6 && t.y > -1e-6 && t.x + t.w < W + 1e-6 && t.y + t.h < H + 1e-6, 'inside the box');
  }
  for (const [i, a] of out.entries()) for (const b of out.slice(i + 1)) assert.ok(a.x + a.w <= b.x + 1e-6 || b.x + b.w <= a.x + 1e-6 || a.y + a.h <= b.y + 1e-6 || b.y + b.h <= a.y + 1e-6, 'no overlap');
}
assert.deepEqual(squarify([], 100, 100), []);
console.log('variants ok');
