import assert from 'node:assert/strict';
import { estimateCost, loadPrices, priceFor } from './pricing.js';

globalThis.fetch = async () => ({
  ok: true,
  headers: new Headers({ 'content-type': 'application/json' }),
  json: async () => ({ models: [
    { id: 'anthropic/claude-opus-4-5', canonical_slug: 'anthropic/claude-opus-4-5-20251101', input: 0.000005, output: 0.000025, cache_read: 0.0000005, cache_write: 0.00000625 },
    { id: 'openai/gpt-5', canonical_slug: null, input: 0.000001, output: 0.000002, cache_read: null, cache_write: null },
  ] }),
});
await loadPrices();
assert.equal(priceFor('claude-opus-4-5-20251101', 'anthropic').id, 'anthropic/claude-opus-4-5');
assert.equal(priceFor('gpt-5-mini', 'openai'), null);
assert.equal(priceFor('gpt-5', 'unknown'), null);
assert.equal(priceFor('openai/gpt-5', 'openrouter').id, 'openai/gpt-5');
assert.equal(estimateCost({ model: 'gpt-5', provider: 'openai', input: 1_000_000, output: 1_000_000 }), 3);
assert.equal(estimateCost({ model: 'gpt-5', provider: 'openai', cache_read: 1 }), null);
assert.equal(estimateCost({ model: 'gpt-5', provider: 'openai', cache_write: 1 }), null);
assert.equal(estimateCost({ model: 'missing', provider: 'openai', input: 1 }), null);
console.log('pricing tests passed');
