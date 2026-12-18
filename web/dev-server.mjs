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
const others = [['grace', 9.2e9], ['linus', 4.1e9], ['margaret', 1.3e9], ['ken', 6.2e8]];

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

const minute = (ms) => Math.floor(ms / 60_000) * 60_000;
const liveUsers = [['grace', 'claude-opus-4-5', 41_200_000, 2], ['linus', 'gpt-5.5', 9_800_000, 5], ['ada', 'claude-sonnet-4-5', 3_100_000, 1], ['ken', 'kimi-k3', 640_000, 11]];

function liveBoard(signedIn) {
  const now = Date.now();
  const users = liveUsers
    .filter(([h]) => h !== 'ada' || (signedIn && user.public))
    .map(([handle, model, total, ago], i) => ({ handle, model, total, recent: Math.round(total * 0.2), last_ms: minute(now - ago * 60_000 - i * 1000) }));
  const feed = [];
  for (let i = 0; i < 14; i++) {
    const u = users[i % users.length];
    const at_ms = minute(now - (i * 70_000 + 30_000));
    if (i % 5 === 4) feed.push({ handle: u.handle, kind: i % 2 ? 'github' : 'wakatime', what: ['push', 'pr_opened', 'pr_merged', 'review'][i % 4], at_ms, delta: i % 2 ? 2 : 2700 });
    else feed.push({ handle: u.handle, kind: 'tokens', at_ms, model: u.model, tokens: Math.round(rand() * 90_000 + 2000) });
  }
  const tokens = users.reduce((s, u) => s + u.recent, 0);
  return { window_ms: 900_000, active_users: users.length, active_devices: users.length + 2, tokens, tokens_per_minute: Math.round(tokens / 15), requests: 312, users, feed };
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

const links = { github: null, wakatime: null };
let codingEnabled = true;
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
  const signedIn = scenario !== 'signed-out';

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
    const rows = others.map(([handle, total]) => ({ handle, total: total * mult, input: total * mult * 0.05, output: total * mult * 0.02, cache_read: total * mult * 0.9, cache_write: total * mult * 0.03 }));
    if (user.public && user.handle && signedIn) rows.push({ handle: user.handle, total: 2.4e9 * mult, input: 1.2e8, output: 4e7, cache_read: 2.1e9, cache_write: 1e8 });
    return json(res, 200, { range: url.searchParams.get('range') ?? '30d', entries: rows.sort((a, b) => b.total - a.total) });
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

  if (path.startsWith('/api/')) {
    if (!signedIn) return json(res, 401, { error: 'not signed in' });
    if (path === '/api/me') {
      if (req.method === 'GET') return json(res, 200, { user: { ...user, github: links.github } });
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
        return json(res, 200, { user: { ...user, github: links.github } });
      }
    }
    if (path === '/api/coding/token' && req.method === 'POST') {
      links.wakatime = 'editor plugin';
      return json(res, 200, { token: 'phtt_wk_demo_key_for_the_mock_server', api_url: `${url.origin}/api/coding` });
    }
    if (path === '/api/coding' && req.method === 'PATCH') {
      codingEnabled = !!(await readBody(req)).enabled;
      return json(res, 204, undefined);
    }
    if (path === '/api/coding' && req.method === 'DELETE') {
      links.wakatime = null;
      delete linkDays.wakatime;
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

  if (path === '/install.sh' || path === '/install.ps1') {
    try {
      const body = await readFile(join(ROOT, path.slice(1)));
      res.writeHead(200, { 'content-type': 'text/plain; charset=utf-8', 'cache-control': 'no-store' });
      return res.end(body);
    } catch {
      return json(res, 404, { error: 'not found' });
    }
  }

  const rel = path === '/' ? 'index.html' : path === '/me' || path === '/install' ? `${path.slice(1)}.html` : normalize(path).replace(/^([/\\])+/, '');
  if (rel.includes('..') || rel.startsWith('dev-server')) return json(res, 404, { error: 'not found' });
  try {
    const data = await readFile(join(ROOT, rel));
    const headers = { 'content-type': TYPES[extname(rel)] ?? 'application/octet-stream', 'content-security-policy': CSP, 'cache-control': 'no-store' };
    let body = data;
    if (rel === 'index.html' || rel === 'me.html') {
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
