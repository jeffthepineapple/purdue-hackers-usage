import { api } from './api.js';

let prices = new Map();

export async function loadPrices() {
  const catalog = await api('/api/prices');
  const next = new Map();
  for (const price of catalog.models) {
    next.set(price.id.toLowerCase(), price);
    if (price.canonical_slug) next.set(price.canonical_slug.toLowerCase(), price);
  }
  prices = next;
  return catalog.updated_ms;
}

export function priceFor(model, provider) {
  if (!model) return null;
  const name = model.toLowerCase();
  if (name.includes('/')) return prices.get(name) ?? null;
  const author = { openai: 'openai', anthropic: 'anthropic', google: 'google' }[provider?.toLowerCase()];
  if (!author) return null;
  const key = `${author}/${name}`;
  return prices.get(key) ?? prices.get(key.replace(/-\d{8}$/, '')) ?? null;
}

export function estimateCost(row) {
  const p = priceFor(row.model, row.provider);
  if (!p) return null;
  if ((row.cache_read && p.cache_read == null) || (row.cache_write && p.cache_write == null)) return null;
  return (row.input || 0) * p.input + (row.output || 0) * p.output +
    (row.cache_read || 0) * (p.cache_read ?? 0) + (row.cache_write || 0) * (p.cache_write ?? 0);
}
