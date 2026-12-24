// Static server plus an in-memory fake of the phtt-server API, for developing the dashboard.
//   bun web/dev-server.mjs [port]        node web/dev-server.mjs [port]
// Scenarios (sticky, stored in a cookie): /?as=signed-out | signed-in | empty | nodata
// Serves /install.sh and /install.ps1 from web/ when present.
// Extras: POST /__dev/drop-stream closes every SSE connection to exercise reconnects.
import http from 'node:http';
import { readFile } from 'node:fs/promises';
import { dirname, extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(fileURLToPath(import.meta.url));
const PORT = Number(process.argv[2] ?? process.env.PORT ?? 8787);
// The same policy phtt-server sends.
const CSP =
  "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: https://id.purduehackers.com https://*.public.blob.vercel-storage.com; connect-src 'self'; font-src 'self'; object-src 'none'";
const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.woff2': 'font/woff2',
  '.jpg': 'image/jpeg',
  '.png': 'image/png',
};
const DAY = 86_400_000;

const SCENARIOS = [
  ['signed-in', 'Signed in with data'],
  ['signed-out', 'Signed out'],
  ['empty', 'Signed in, no devices'],
  ['nodata', 'Device paired, no data'],
];
const DEMO_CSS = `.demo-banner{border-bottom:2px solid currentColor;padding:8px 16px;font:14px/1.4 system-ui,sans-serif;background:#fff3b0;color:#1a1a1a;display:flex;flex-wrap:wrap;gap:6px 16px;align-items:center}
.demo-banner strong{text-transform:uppercase;letter-spacing:.04em}
.demo-banner ul{display:flex;flex-wrap:wrap;gap:6px 12px;list-style:none;margin:0;padding:0}
.demo-banner a{color:#1a1a1a;text-decoration:underline;padding:2px 0}
.demo-banner a[aria-current=page]{font-weight:700;text-decoration:none;border-bottom:2px solid #1a1a1a}
`;
function demoBanner(scenario) {
  const links = SCENARIOS.map(([id, label]) => `<li><a href="?as=${id}"${id === scenario ? ' aria-current="page"' : ''}>${label}</a></li>`).join('');
  return `<div class="demo-banner" role="region" aria-label="Demo data notice"><p><strong>Demo / sample data.</strong> Nothing here is real usage. Mock server for development only.</p><nav aria-label="Demo scenarios"><ul>${links}</ul></nav></div>`;
}
function demoPage(html, scenario) {
  return html
    .replace('</head>', '  <link rel="stylesheet" href="/__dev/demo.css">\n</head>')
    .replace('  <header class="top">', `  ${demoBanner(scenario)}\n  <header class="top">`);
}

/* ---------- fake data ---------- */

const MODELS = [
  { agent: 'claude-code', provider: 'anthropic', model: 'claude-opus-4-5-20251101', host: null, scale: 1.0 },
  { agent: 'claude-code', provider: 'anthropic', model: 'claude-sonnet-4-5', host: 't3', scale: 0.7 },
  { agent: 'codex', provider: 'openai', model: 'gpt-5.5', host: null, scale: 0.9 },
  { agent: 'codex', provider: 'openai', model: 'gpt-5-mini', host: 't3', scale: 0.3 },
  { agent: 'omp', provider: 'anthropic', model: 'claude-haiku-4-5', host: null, scale: 0.4 },
  { agent: 'omp', provider: 'openrouter', model: 'moonshotai/kimi-k3', host: null, scale: 0.25 },
  { agent: 'pi', provider: 'google', model: 'gemini-2.5-pro', host: null, scale: 0.2 },
];

let seed = 7;
const rand = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32);
const utcDay = (ms) => new Date(ms).toISOString().slice(0, 10);

const buckets = new Map();
function bucketKey(m, day) {
  return `${day}|${m.agent}|${m.provider}|${m.model}|${m.host}`;
}
function addUsage(m, ts, tokens) {
  const key = bucketKey(m, utcDay(ts));
  let b = buckets.get(key);
  if (!b) buckets.set(key, (b = { ts: Date.UTC(...utcDay(ts).split('-').map((x, i) => (i === 1 ? x - 1 : +x))), m, input: 0, output: 0, cache_read: 0, cache_write: 0, requests: 0 }));
  for (const k of ['input', 'output', 'cache_read', 'cache_write']) b[k] += tokens[k];
  b.requests += 1;
}
function randomTokens(scale = 1) {
  const input = Math.round(rand() * 6000 * scale);
  return { input, output: Math.round(rand() * 1800 * scale), cache_read: Math.round(rand() * 90_000 * scale), cache_write: Math.round(rand() * 6000 * scale) };
}
function seedHistory() {
  const now = Date.now();
  for (let d = 59; d >= 0; d--) {
    const wave = 0.4 + 0.6 * Math.abs(Math.sin(d / 5));
    for (const m of MODELS) {
      if (rand() < 0.15) continue;
      const n = Math.round((2 + rand() * 18) * wave * m.scale);
      for (let i = 0; i < n; i++) addUsage(m, now - d * DAY - rand() * 0.9 * DAY * (d === 0 ? 0.4 : 1), randomTokens(m.scale));
    }
  }
}
seedHistory();

const devices = [
  { id: 'dev_a1', name: 'dill-laptop', platform: 'linux', cli_version: '0.1.0', created_ms: Date.now() - 20 * DAY, last_seen_ms: Date.now() - 40_000, revoked: false,
    sources: [
      { agent: 'claude-code', state: 'active', last_event_ms: Date.now() - 40_000, detail: null },
      { agent: 'codex', state: 'idle', last_event_ms: Date.now() - 3 * DAY, detail: null },
      { agent: 'omp', state: 'active', last_event_ms: Date.now() - 600_000, detail: null },
      { agent: 'pi', state: 'unsupported', last_event_ms: 0, detail: 'unrecognized session format' },
    ] },
  { id: 'dev_b2', name: 'lab-mac-mini-with-a-rather-long-hostname', platform: 'macos', cli_version: '0.1.0', created_ms: Date.now() - 9 * DAY, last_seen_ms: Date.now() - 2 * 3_600_000, revoked: false,
    sources: [
      { agent: 'codex', state: 'error', last_event_ms: Date.now() - 5 * 3_600_000, detail: 'read failed' },
      { agent: 'claude-code', state: 'paused', last_event_ms: 0, detail: null },
    ] },
  { id: 'dev_c3', name: 'old-desktop', platform: 'windows', cli_version: '0.0.9', created_ms: Date.now() - 50 * DAY, last_seen_ms: Date.now() - 12 * DAY, revoked: true, sources: [] },
];

const user = { id: 'u_1', name: 'Ada Lovelace', handle: 'ada', public: true, picture: 'https://id.purduehackers.com/avatar/demo.svg' };
let profile = { visibility: 'private', bio: 'Analytical engines, mostly.\nCurrently teaching one to weave.', link: 'https://example.com/ada', accent: 'yellow', sections: ['stats', 'badges', 'year', 'models', 'agents'], pins: [] };
// grace is public and styled, linus is members only, radia is private, everyone else is public.
const LOOKS = { grace: { accent: 'pink', sections: ['badges', 'year', 'agents'], pins: ['tokens-3', 'streak-2'], bio: 'Compilers, nanoseconds and moths.' }, linus: { visibility: 'members' }, radia: { visibility: 'private' } };
const lookOf = (handle) => (handle === user.handle ? profile : { visibility: 'public', bio: '', link: '', accent: 'yellow', sections: ['stats', 'badges', 'year', 'models', 'agents'], pins: [], ...LOOKS[handle] });
const openTo = (handle) => { const v = lookOf(handle).visibility; return v === 'private' ? null : v; };
// [handle, base tokens over 30 days, model, how often they act (0 = never live)]
const others = [
  ['grace', 9.2e9, 'claude-opus-4-5', 3], ['linus', 4.1e9, 'gpt-5.5', 3], ['radia', 3.6e9, 'claude-sonnet-4-5', 2], ['margaret', 1.3e9, 'gpt-5.5', 2],
  ['barbara', 9.8e8, 'gemini-2.5-pro', 1], ['ken', 6.2e8, 'kimi-k3', 1], ['hedy', 5.9e8, 'claude-opus-4-5', 2], ['dennis', 2.4e8, 'gpt-5-mini', 0],
  ['annie', 9.1e7, 'claude-haiku-4-5', 1], ['alan', 3.3e7, 'gpt-5.5', 0],
];

/* ---------- scenario via cookie ---------- */

function scenarioOf(req) {
  return /(?:^|;\s*)phtt_dev=([a-z-]+)/.exec(req.headers.cookie ?? '')?.[1] ?? 'signed-in';
}

/* ---------- stats ---------- */

function stats(range) {
  const now = Date.now();
  const span = { '24h': DAY, '7d': 7 * DAY, '30d': 30 * DAY }[range];
  const since = span ? now - span : 0;
  const empty = () => ({ input: 0, output: 0, cache_read: 0, cache_write: 0, requests: 0 });
  const add = (a, b) => { for (const k of ['input', 'output', 'cache_read', 'cache_write', 'requests']) a[k] += b[k]; };
  const totals = { ...empty(), reasoning: 0 };
  const days = new Map();
  const agents = new Map(), models = new Map(), hosts = new Map();
  if (span) for (let t = utcDay(since) ; t <= utcDay(now); t = utcDay(Date.parse(t) + DAY)) days.set(t, empty());
  for (const b of buckets.values()) {
    if (b.ts + DAY <= since) continue;
    add(totals, b);
    totals.reasoning += Math.round(b.output * 0.3);
    const day = utcDay(b.ts);
    days.set(day, days.get(day) ?? empty());
    add(days.get(day), b);
    for (const [map, key, extra] of [[agents, b.m.agent, { agent: b.m.agent }], [models, `${b.m.agent}|${b.m.provider}|${b.m.model}`, { provider: b.m.provider, model: b.m.model, agent: b.m.agent }], [hosts, b.m.host, { host: b.m.host }]]) {
      if (!map.has(key)) map.set(key, { ...extra, ...empty() });
      add(map.get(key), b);
    }
  }
  const tot = (r) => r.input + r.output + r.cache_read + r.cache_write;
  const sorted = (m) => [...m.values()].sort((a, b) => tot(b) - tot(a));
  return {
    range, since_ms: since, totals,
    by_day: [...days].sort(([a], [b]) => (a < b ? -1 : 1)).map(([day, v]) => ({ day, ...v })),
    by_hour: hourRows(totals.requests),
    by_agent: sorted(agents), by_model: sorted(models), by_host: sorted(hosts),
  };
}

const HOUR_WEIGHTS = [1, 1, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 5, 4, 6, 7, 8, 7, 5, 4, 5, 6, 4, 2];
function hourRows(requests) {
  const sum = HOUR_WEIGHTS.reduce((a, b) => a + b, 0);
  return HOUR_WEIGHTS.map((w, hour) => ({ hour, input: 0, output: 0, cache_read: 0, cache_write: 0, requests: Math.round((requests * w) / sum) })).filter((r) => r.requests > 0);
}

/* ---------- live board and linked activity ---------- */

// One growing event log drives both the feed and the leaderboard, so repeat polls agree with each other.
const minute = (ms) => Math.floor(ms / 60_000) * 60_000;
const WINDOW_MS = 900_000;
const sim = new Map([...others.map(([handle, , model, rate]) => [handle, { handle, model, rate }]), ['ada', { handle: 'ada', model: 'claude-sonnet-4-5', rate: 2 }]]
  .map(([k, p]) => [k, { ...p, tokens: 0, commits: 0, coding_s: 0 }]));
const actors = [...sim.values()].flatMap((p) => Array(p.rate).fill(p));
let events = [];
function act(at) {
  const p = actors[Math.floor(rand() * actors.length)];
  const roll = rand();
  if (roll < 0.72) {
    const tokens = Math.round(rand() ** 3 * 2_400_000 + 4000);
    p.tokens += tokens;
    const same = events.find((e) => e.kind === 'tokens' && e.handle === p.handle && e.at_ms === minute(at));
    if (same) same.tokens += tokens, same.requests++;
    else events.push({ handle: p.handle, kind: 'tokens', at_ms: minute(at), model: p.model, tokens, requests: 1 });
  } else if (roll < 0.95) {
    const what = ['push', 'push', 'push', 'pr_opened', 'pr_merged', 'review', 'issue', 'comment', 'push', 'release'][Math.floor(rand() * 10)];
    const delta = what === 'push' ? 1 + Math.floor(rand() * 5) : 1;
    if (what === 'push') p.commits += delta;
    events.push({ handle: p.handle, kind: 'github', what, at_ms: minute(at), delta });
  } else {
    const delta = 300 + Math.round(rand() * 1500);
    p.coding_s += delta;
    events.push({ handle: p.handle, kind: 'wakatime', at_ms: minute(at), delta });
  }
}
for (let t = Date.now() - WINDOW_MS; t < Date.now(); t += 24_000) act(t);
setInterval(() => { act(Date.now()); events = events.filter((e) => e.at_ms > Date.now() - WINDOW_MS); }, 4000);

function liveBoard(signedIn) {
  const seen = events.filter((e) => e.handle !== 'ada' || (signedIn && user.public)).map((e) => (e.handle === 'ada' ? { ...e, handle: user.handle } : e));
  const users = new Map();
  let requests = 0;
  for (const e of seen) {
    if (e.kind !== 'tokens') continue;
    const u = users.get(e.handle) ?? { handle: e.handle, model: e.model, total: 0, recent: 0, last_ms: 0 };
    u.recent += e.tokens;
    u.last_ms = Math.max(u.last_ms, e.at_ms);
    requests += e.requests;
    users.set(e.handle, u);
  }
  for (const u of users.values()) u.total = Math.round((others.find(([h]) => h === u.handle)?.[1] ?? 2.4e9) * 2.5 + u.recent);
  const tokens = [...users.values()].reduce((s, u) => s + u.recent, 0);
  return { now_ms: Date.now(), feed_from_ms: Date.now() - WINDOW_MS, window_minutes: 15, active_users: users.size, active_devices: users.size + 2, tokens, tokens_per_minute: Math.round(tokens / 15), requests,
    users: [...users.values()].sort((a, b) => b.recent - a.recent), feed: seen.sort((a, b) => b.at_ms - a.at_ms).map(({ requests: _, ...e }) => e) };
}

function activityDays(kind) {
  const days = [];
  for (let i = 364; i >= 0; i--) {
    const wave = Math.abs(Math.sin(i / 9)) * Math.abs(Math.cos(i / 31));
    if (rand() < 0.35 || (i % 7 > 4 && rand() < 0.6)) continue;
    const value = kind === 'github' ? Math.round(wave * 12) : Math.round(wave * 4.5 * 3600);
    if (value > 0) days.push({ day: utcDay(Date.now() - i * DAY), value });
  }
  return days;
}

// One made-up year per member, kept so a reload shows the same numbers. dennis is brand new.
const memberYears = new Map();
function memberProfile(handle, signedIn) {
  const mine = handle === user.handle && signedIn;
  const i = others.findIndex(([h]) => h === handle);
  if (!mine && i < 0 && handle !== user.handle) return null;
  const { visibility, ...look } = lookOf(handle);
  if (!(mine || visibility === 'public' || (visibility === 'members' && signedIn))) return null;
  const fresh = handle === 'dennis';
  const base = fresh ? 4e5 : i < 0 ? 6e9 : others[i][1] * 2.5;
  if (!memberYears.has(handle)) {
    const wave = fresh ? [{ day: utcDay(Date.now()), value: 1 }] : activityDays('github');
    const sum = wave.reduce((s, d) => s + d.value, 0);
    memberYears.set(handle, { tokens: wave.map((d) => ({ day: d.day, value: Math.round((d.value / sum) * base) })), github: fresh ? [] : activityDays('github'), wakatime: fresh ? [] : activityDays('wakatime') });
  }
  const days = memberYears.get(handle);
  const sum = (list) => list.reduce((s, d) => s + d.value, 0);
  const tokens = sum(days.tokens), commits = sum(days.github), coding_s = sum(days.wakatime);
  const best_day = Math.max(...days.tokens.map((d) => d.value));
  const longest = fresh ? 1 : 8 + (i + 1), models = fresh ? 1 : 6, agents = fresh ? 1 : 3;
  const badge = (id, value, tiers) => ({ id, value, tiers, level: tiers.filter((t) => value >= t).length });
  const share = (names, key) => names.map((n, k) => ({ [key]: n, tokens: Math.round(tokens * [0.55, 0.25, 0.12, 0.05, 0.03][k]) }));
  const p = {
    handle, picture: i < 0 ? upload?.url ?? user.picture : null, mine, ...look, ...(mine && { visibility }),
    joined_ms: Date.now() - 80 * DAY, rank: fresh ? null : mine ? 4 : i + 1,
    totals: { input: Math.round(tokens * 0.05), output: Math.round(tokens * 0.02), cache_write: Math.round(tokens * 0.05), cache_read: Math.round(tokens * 0.88), requests: Math.round(tokens / 90_000) },
    commits, coding_s, active_days: days.tokens.length, best_day, streak: { current: fresh ? 1 : 5, longest },
    by_model: share(fresh ? ['gpt-5-mini'] : ['claude-opus-4-5', 'gpt-5.5', 'claude-sonnet-4-5', 'gemini-2.5-pro', 'kimi-k3'], 'model'),
    by_agent: share(fresh ? ['codex'] : ['claude-code', 'codex', 'omp'], 'agent'),
    days,
    badges: [badge('tokens', tokens, [1e9, 1e10, 5e10, 1.5e11]), badge('best_day', best_day, [1e8, 4e8, 1e9, 2.5e9]), badge('streak', longest, [14, 45, 120, 365]), badge('days', days.tokens.length, [30, 120, 365, 730]),
      badge('models', models, [10, 20, 35, 50]), badge('agents', agents, [2, 3, 4]), badge('commits', commits, [250, 1500, 4000, 10_000]), badge('coding', coding_s, [180_000, 720_000, 2_160_000, 5_400_000])],
  };
  if (!mine) {
    const hide = { stats: ['rank', 'totals', 'commits', 'coding_s', 'active_days', 'best_day', 'streak'], badges: ['badges', 'pins'], year: ['days'], models: ['by_model'], agents: ['by_agent'] };
    if (!look.sections.includes('stats')) p.badges.forEach((b) => (b.value = null));
    for (const [id, keys] of Object.entries(hide)) if (!look.sections.includes(id)) keys.forEach((k) => delete p[k]);
  }
  return p;
}

let upload = null; // { id, type, bytes }
const links = { github: null, wakatime: null };
let codingEnabled = false;
const linkDays = {};
function activity() {
  const out = {};
  for (const kind of ['github', 'wakatime']) {
    const days = links[kind] ? (linkDays[kind] ??= activityDays(kind)) : [];
    out[kind] = {
      configured: kind !== 'github' || process.env.DEV_GITHUB !== '0',
      link: links[kind] ? { account: links[kind], synced_ms: Date.now() - 4 * 60_000, error: null, enabled: kind === 'wakatime' ? codingEnabled : undefined } : null,
      since_ms: Date.now() - 365 * DAY,
      total: days.reduce((s, d) => s + d.value, 0),
      days,
    };
  }
  return out;
}

function emptyStats(range) {
  const z = { input: 0, output: 0, cache_read: 0, cache_write: 0, requests: 0 };
  const n = { '24h': 2, '7d': 7, '30d': 30 }[range] ?? 0;
  return { range, since_ms: Date.now() - n * DAY, totals: { ...z, reasoning: 0 },
    by_day: Array.from({ length: n }, (_, i) => ({ day: utcDay(Date.now() - (n - 1 - i) * DAY), ...z })), by_agent: [], by_model: [], by_host: [] };
}

/* ---------- SSE ---------- */

const clients = new Set();
function emit(event, data) {
  for (const res of clients) res.write(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
}
setInterval(() => {
  if (!clients.size) return;
  const burst = 1 + Math.floor(rand() * 3);
  for (let i = 0; i < burst; i++) {
    const m = MODELS[Math.floor(rand() * MODELS.length)];
    const tokens = randomTokens(m.scale);
    const ts = Date.now();
    addUsage(m, ts, tokens);
    emit('usage', { agent: m.agent, provider: m.provider, model: m.model, ts_ms: ts, ...tokens });
  }
  devices[0].last_seen_ms = Date.now();
  emit('device', { id: devices[0].id, last_seen_ms: devices[0].last_seen_ms });
}, 2000);
setInterval(() => { for (const res of clients) res.write(': keepalive\n\n'); }, 20_000);

/* ---------- http ---------- */

const json = (res, status, body, extra = {}) => {
  if (status === 204) {
    res.writeHead(204, { 'cache-control': 'no-store', ...extra });
    return res.end();
  }
  res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store', ...extra });
  res.end(body === undefined ? '' : JSON.stringify(body));
};
const readBody = (req) => new Promise((ok) => { let s = ''; req.on('data', (c) => (s += c)); req.on('end', () => ok(s ? JSON.parse(s) : {})); });

async function handle(req, res) {
  const url = new URL(req.url, 'http://x');
  const path = url.pathname;
  const scenario = scenarioOf(req);
  // Embeds send no cookie, and phtt-server treats them as a stranger.
  const signedIn = scenario !== 'signed-out' && !/\/embed\/(u|leaderboard)/.test(req.headers.referer ?? '');

  if (req.method !== 'GET' && req.method !== 'HEAD' && !path.startsWith('/__dev') && req.headers['x-requested-with'] !== 'phtt') {
    return json(res, 403, { error: 'missing X-Requested-With: phtt' });
  }

  if (path === '/auth/login') {
    res.writeHead(302, { location: '/', 'set-cookie': 'phtt_dev=signed-in; Path=/' });
    return res.end();
  }
  if (path === '/auth/logout' && req.method === 'POST') return json(res, 204, undefined, { 'set-cookie': 'phtt_dev=signed-out; Path=/' });
  if (path === '/__dev/demo.css') {
    res.writeHead(200, { 'content-type': TYPES['.css'], 'content-security-policy': CSP, 'cache-control': 'no-store' });
    return res.end(DEMO_CSS);
  }
  if (path === '/__dev/drop-stream') {
    for (const c of clients) c.end();
    return json(res, 200, { dropped: clients.size });
  }
  if (path === '/api/leaderboard') {
    const mult = { '7d': 0.15, '30d': 1, all: 2.5 }[url.searchParams.get('range')] ?? 1;
    const by = { coding: 'coding_s', commits: 'commits' }[url.searchParams.get('by')] ?? 'total';
    const row = (handle, base, i, live) => {
      const total = Math.round(base * mult) + live.tokens;
      const [output, input, cache_write] = [0.012 + (i % 4) * 0.004, 0.03 + (i % 3) * 0.02, 0.03 + (i % 5) * 0.01].map((share) => Math.round(total * share));
      return { handle, total, input, output, cache_write, cache_read: total - input - output - cache_write,
        coding_s: Math.round(((i * 7919) % 40 + 3) * 3600 * mult) + live.coding_s, commits: Math.round(((i * 31) % 90 + 2) * mult) + live.commits, profile: openTo(handle) };
    };
    const rows = others.map(([handle, base], i) => row(handle, base, i, sim.get(handle)));
    if (user.public && user.handle && signedIn) rows.push({ ...row(user.handle, 2.4e9, 5, sim.get('ada')), picture: upload?.url ?? null });
    return json(res, 200, { range: url.searchParams.get('range') ?? '30d', by: url.searchParams.get('by') ?? 'tokens', entries: rows.filter((r) => r[by] > 0).sort((a, b) => b[by] - a[by]) });
  }

  if (path === '/api/prices') return json(res, 200, { updated_ms: Date.now(), models: [
    { id: 'openai/gpt-5.5', canonical_slug: null, input: 0.00000125, output: 0.00001, cache_read: 0.000000125, cache_write: null },
    { id: 'anthropic/claude-opus-4-5', canonical_slug: null, input: 0.000005, output: 0.000025, cache_read: 0.0000005, cache_write: 0.00000625 },
  ] });
  if (path === '/api/public/live') return json(res, 200, liveBoard(signedIn), { 'cache-control': 'public, max-age=5' });
  if (path === '/api/public/summary') {
    const range = url.searchParams.get('range') ?? '30d';
    const s = stats(range);
    return json(res, 200, { range, participants: 41, totals: s.totals, by_day: s.by_day, by_model: s.by_model.map(({ provider, model, ...r }) => ({ provider, model, ...r })) });
  }
  if (path === '/api/public/activity') {
    const sum = (kind) => ({ since_ms: Date.now() - 365 * DAY, days: activityDays(kind) });
    return json(res, 200, { github: sum('github'), wakatime: sum('wakatime') });
  }

  if (path.startsWith('/api/public/users/')) {
    const p = memberProfile(decodeURIComponent(path.slice('/api/public/users/'.length)), signedIn);
    return p ? json(res, 200, p) : json(res, 404, { error: 'not found' });
  }

  if (path.startsWith('/api/public/picture/')) {
    if (!upload || path !== upload.url) return json(res, 404, { error: 'not found' });
    res.writeHead(200, { 'content-type': upload.type, 'x-content-type-options': 'nosniff', 'cache-control': 'public, max-age=31536000, immutable' });
    return res.end(upload.bytes);
  }

  if (path.startsWith('/api/')) {
    if (!signedIn) return json(res, 401, { error: 'not signed in' });
    if (path === '/api/me') {
      if (req.method === 'GET') return json(res, 200, { user: { ...user, picture: upload?.url ?? user.picture, github: links.github } });
      if (req.method === 'DELETE') return json(res, 204, undefined, { 'set-cookie': 'phtt_dev=signed-out; Path=/' });
      if (req.method === 'PATCH') {
        const body = await readBody(req);
        if (body.handle !== undefined) {
          if (!/^[a-z0-9_-]{2,32}$/.test(body.handle)) return json(res, 400, { error: 'invalid handle' });
          if (body.handle === 'grace') return json(res, 409, { error: 'handle is already taken' });
          user.handle = body.handle;
        }
        if (body.public !== undefined) user.public = !!body.public;
        if (body.github !== undefined) {
          if (body.github === '') (links.github = null), delete linkDays.github;
          else if (!/^[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?$/.test(body.github)) return json(res, 400, { error: 'invalid GitHub username' });
          else links.github = body.github;
        }
        return json(res, 200, { user: { ...user, picture: upload?.url ?? user.picture, github: links.github } });
      }
    }
    if (path === '/api/me/profile' && req.method === 'PUT') {
      const body = await readBody(req);
      if ([...body.bio.trim()].length > 280) return json(res, 400, { error: 'bio must be at most 280 characters with no control characters' });
      if (body.link && !/^https?:\/\/[^\s/@]+(\/\S*)?$/i.test(body.link)) return json(res, 400, { error: 'link must be a full http or https address' });
      profile = { ...body, bio: body.bio.trim() };
      return json(res, 204);
    }
    if (path === '/api/me/picture') {
      if (req.method === 'PUT') {
        const parts = [];
        for await (const c of req) parts.push(c);
        const bytes = Buffer.concat(parts);
        const type = bytes.subarray(1, 4).equals(Buffer.from('PNG')) ? 'image/png' : bytes[0] === 0xff ? 'image/jpeg' : bytes.subarray(8, 12).equals(Buffer.from('WEBP')) ? 'image/webp' : null;
        if (!type) return json(res, 400, { error: 'picture must be a PNG, JPEG or WebP image' });
        if (bytes.length > 256 * 1024) return json(res, 413, { error: 'picture must be 256 KB or smaller' });
        upload = { url: `/api/public/picture/${Date.now()}`, type, bytes };
      } else upload = null;
      return json(res, 200, { user: { ...user, picture: upload?.url ?? user.picture, github: links.github } });
    }
    if (path === '/api/coding' && req.method === 'PATCH') {
      codingEnabled = !!(await readBody(req)).enabled;
      links.wakatime = 'editor plugin';
      return json(res, 204, undefined);
    }
    if (path === '/api/activity') return json(res, 200, activity());
    if (path === '/api/stats') {
      const range = url.searchParams.get('range') ?? '30d';
      return json(res, 200, scenario === 'signed-in' ? stats(range) : emptyStats(range));
    }
    if (path === '/api/devices' && req.method === 'GET') return json(res, 200, { devices: scenario === 'empty' ? [] : scenario === 'nodata' ? [{ ...devices[0], sources: [] }] : devices });
    const m = /^\/api\/devices\/([^/]+)$/.exec(path);
    if (m && req.method === 'PATCH') {
      const dev = devices.find((d) => d.id === decodeURIComponent(m[1]));
      if (!dev) return json(res, 404, { error: 'not found' });
      const body = await readBody(req);
      if (typeof body.nickname !== 'string' || [...body.nickname.trim()].length > 80 || /[\x00-\x1f\x7f-\x9f]/.test(body.nickname.trim())) return json(res, 400, { error: 'invalid nickname' });
      dev.nickname = body.nickname.trim() || null;
      return json(res, 204);
    }
    if (m && req.method === 'DELETE') {
      const dev = devices.find((d) => d.id === m[1]);
      if (!dev) return json(res, 404, { error: 'no such device' });
      dev.revoked = true;
      if (url.searchParams.get('purge') === '1') buckets.clear();
      return json(res, 204);
    }
    if (path === '/api/stream') {
      res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-store', connection: 'keep-alive' });
      res.write(': hello\n\n');
      clients.add(res);
      req.on('close', () => clients.delete(res));
      return;
    }
    return json(res, 404, { error: 'not found' });
  }

  // Prototype pages live outside web/ because everything in web/ is compiled into the server binary.
  const variant = /^\/variants(?:\/(.*))?$/.exec(path);
  if (variant) {
    if (variant[1] === undefined) return res.writeHead(302, { location: '/variants/' }).end();
    const rel = normalize(variant[1] || 'index.html');
    if (rel.includes('..')) return json(res, 404, { error: 'not found' });
    const file = extname(rel) ? rel : `${rel}.html`;
    try {
      const data = await readFile(join(ROOT, '..', 'variants', file));
      const html = extname(file) === '.html';
      res.writeHead(200, { 'content-type': TYPES[extname(file)] ?? 'application/octet-stream', 'content-security-policy': CSP, 'cache-control': 'no-store' });
      return res.end(html ? data.toString('utf8').replace('<body>', '<body>\n  <p class="sample">Sample data from the mock server. <a href="/variants/">All variants</a></p>') : data);
    } catch {
      return json(res, 404, { error: 'not found' });
    }
  }

  if (path === '/install.sh' || path === '/install.ps1') {
    try {
      const body = await readFile(join(ROOT, path.slice(1)));
      res.writeHead(200, { 'content-type': 'text/plain; charset=utf-8', 'cache-control': 'no-store' });
      return res.end(body);
    } catch {
      return json(res, 404, { error: 'not found' });
    }
  }

  const rel = path === '/' ? 'index.html' : path.startsWith('/u/') ? 'user.html' : path.startsWith('/embed/') ? 'frame.html' : path === '/me' || path === '/install' || path === '/embed' ? `${path.slice(1)}.html` : normalize(path).replace(/^([/\\])+/, '');
  if (rel.includes('..') || rel.startsWith('dev-server')) return json(res, 404, { error: 'not found' });
  try {
    const data = await readFile(join(ROOT, rel));
    const headers = { 'content-type': TYPES[extname(rel)] ?? 'application/octet-stream', 'content-security-policy': CSP, 'cache-control': 'no-store' };
    let body = data;
    if (rel === 'index.html' || rel === 'me.html' || rel === 'user.html') {
      const asParam = url.searchParams.get('as');
      const as = SCENARIOS.some(([id]) => id === asParam) ? asParam : null;
      if (as) headers['set-cookie'] = `phtt_dev=${as}; Path=/`;
      body = demoPage(data.toString('utf8'), as ?? scenario);
    }
    res.writeHead(200, headers);
    res.end(body);
  } catch {
    json(res, 404, { error: 'not found' });
  }
}

http.createServer((req, res) => handle(req, res).catch((e) => json(res, 500, { error: String(e) }))).listen(PORT, '127.0.0.1', () => {
  console.log(`dev server on http://127.0.0.1:${PORT}  (?as=signed-out|signed-in|empty|nodata)`);
});
