import { api, ApiError } from './api.js';
import { $, h } from './dom.js';
import { renderChart, SERIES } from './chart.js';
import { agentName, compact, dayLabel, exact, fmtUsd, relTime, rowTotal, utcDay } from './format.js';
import { estimateCost } from './pricing.js';

const BASE = location.origin;
const PROFILE_VIEW = new URLSearchParams(location.search).get('view') === 'profile';
const INSTALLS = [
  ['macOS and Linux', `curl --proto '=https' --tlsv1.2 -LsSf ${BASE}/install.sh | sh`],
  ['Windows (PowerShell)', `irm ${BASE}/install.ps1 | iex`],
];
const RANGE_NAMES = { '24h': 'the last 24 hours', '7d': 'the last 7 days', '30d': 'the last 30 days', all: 'all time' };
const SOURCE_STATES = ['active', 'idle', 'unsupported', 'error', 'paused'];
const MODEL_PREVIEW = 10;
const REFRESH_MS = 5 * 60 * 1000;
const TRAILING_REFETCH_MS = 30 * 1000;

const state = {
  me: null,
  range: '7d',
  stats: null,
  devices: null,
  showCache: true,
  allModels: false,
  lbRange: '30d',
  es: null,
  dropped: false,
  timers: {},
};
let statsSeq = 0;
let leaderboardSeq = 0;

const els = {
  boot: $('#boot'),
  signedOut: $('#signed-out'),
  dash: $('#dash'),
  live: $('#live'),
  liveText: $('#live-text'),
  nav: $('#top-nav'),
  who: $('#who'),
  whoName: $('#who-name'),
};

/* ---------- small helpers ---------- */

let toastTimer;
function toast(message) {
  const el = $('#toast');
  el.textContent = message;
  el.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove('show'), 4000);
}

function setText(el, text) {
  el.textContent = text ?? '';
  el.hidden = !text;
}

function replay(el, cls = 'flash') {
  el.classList.remove(cls);
  void el.offsetWidth;
  el.classList.add(cls);
}

function installBlock() {
  return h(
    'div',
    { class: 'install' },
    INSTALLS.map(([os, cmd]) => {
      const code = h('code', {}, cmd);
      const copy = h('button', { class: 'btn small', type: 'button', 'aria-label': `Copy ${os} install command` }, 'Copy');
      let timer;
      copy.addEventListener('click', async () => {
        clearTimeout(timer);
        try {
          await navigator.clipboard.writeText(cmd);
          copy.textContent = 'Copied';
        } catch {
          const range = document.createRange();
          range.selectNodeContents(code);
          getSelection().removeAllRanges();
          getSelection().addRange(range);
          copy.textContent = 'Press Ctrl+C';
        }
        timer = setTimeout(() => (copy.textContent = 'Copy'), 2500);
      });
      return h('div', { class: 'command' }, h('p', { class: 'command-label' }, os), h('pre', {}, code), copy);
    }),
  );
}

function fillInstalls() {
  for (const slot of document.querySelectorAll('[data-install]')) slot.replaceChildren(installBlock());
}

function confirmDialog({ title, body, confirmLabel, phrase }) {
  const dlg = $('#confirm');
  $('#confirm-title').textContent = title;
  $('#confirm-body').textContent = body;
  const ok = $('#confirm-ok');
  ok.textContent = confirmLabel;
  const typed = $('#confirm-typed');
  const input = $('#confirm-input');
  typed.hidden = !phrase;
  input.value = '';
  ok.disabled = !!phrase;
  if (phrase) {
    $('#confirm-label').textContent = `Type "${phrase}" to confirm`;
    input.oninput = () => (ok.disabled = input.value.trim() !== phrase);
  }
  dlg.returnValue = '';
  dlg.showModal();
  return new Promise((resolve) =>
    dlg.addEventListener('close', () => resolve(dlg.returnValue === 'ok'), { once: true }),
  );
}

/* ---------- auth state ---------- */

function showSignedOut() {
  stopLive();
  state.me = null;
  state.stats = null;
  state.devices = null;
  els.boot.hidden = true;
  els.dash.hidden = true;
  els.signedOut.hidden = false;
  els.nav.hidden = false;
  els.who.hidden = true;
  els.live.hidden = true;
  $('#profile-action').href = '/auth/login';
  $('#profile-action').firstChild.textContent = 'Sign in with ID';
  document.title = 'Token Tracker for Purdue Hackers (Unofficial)';
}

async function showSignedIn(me) {
  state.me = me;
  els.boot.hidden = true;
  els.signedOut.hidden = PROFILE_VIEW;
  els.dash.hidden = !PROFILE_VIEW;
  els.nav.hidden = PROFILE_VIEW;
  els.who.hidden = false;
  $('#profile-action').href = '/?view=profile';
  $('#profile-action').firstChild.textContent = 'View your profile';
  els.whoName.textContent = me.user.name || me.user.handle || 'You';
  $('#set-public').checked = !!me.user.public;
  $('#set-handle').value = me.user.handle ?? '';
  if (PROFILE_VIEW) {
    await Promise.all([loadStats(), loadDevices()]);
    startLive();
  }
}

function onAuthLost(err) {
  if (err instanceof ApiError && err.status === 401) {
    showSignedOut();
    loadLeaderboard();
    return true;
  }
  return false;
}

/* ---------- stats ---------- */

async function loadStats() {
  const seq = ++statsSeq;
  $('#totals').setAttribute('aria-busy', 'true');
  try {
    const stats = await api(`/api/stats?range=${encodeURIComponent(state.range)}`);
    if (seq !== statsSeq) return;
    state.stats = stats;
    setText($('#stats-error'), '');
    renderStats();
  } catch (err) {
    if (seq !== statsSeq || onAuthLost(err)) return;
    setText($('#stats-error'), `Could not load usage: ${err.message}`);
  } finally {
    if (seq === statsSeq) $('#totals').setAttribute('aria-busy', 'false');
  }
}

function sortedByTotal(rows) {
  return [...rows].sort((a, b) => rowTotal(b) - rowTotal(a));
}

function renderStats(flash = new Set()) {
  const s = state.stats;
  if (!s) return;
  const t = s.totals;
  const values = {
    total: rowTotal(t),
    input: t.input || 0,
    output: t.output || 0,
    cache_read: t.cache_read || 0,
    cache_write: t.cache_write || 0,
    requests: t.requests || 0,
  };
  for (const [key, value] of Object.entries(values)) {
    const cell = $(`#totals [data-key="${key}"]`);
    const v = $('.v', cell);
    const next = compact(value);
    v.textContent = next;
    v.title = exact(value);
    v.setAttribute('aria-hidden', 'true');
    $('.x', cell).textContent = exact(value);
    if (flash.has(key)) replay(cell);
  }
  const sub = $('#totals [data-key="output"] .sub');
  sub.textContent = t.reasoning ? `incl. ${compact(t.reasoning)} reasoning` : '';
  sub.title = t.reasoning ? `${exact(t.reasoning)} reasoning tokens, already counted in output` : '';

  renderNotice();
  renderDays(flash);
  renderBars($('#by-agent'), s.by_agent, (r) => agentName(r.agent));
  renderBars($('#by-host'), s.by_host, (r) => r.host ?? 'Standalone (no host app)');
  renderModels();
}

function renderNotice() {
  const notice = $('#notice');
  const slot = $('[data-install]', notice);
  const empty = !state.stats || state.stats.totals.requests > 0;
  let text = '';
  let showInstall = false;
  if (!empty) {
    if (state.devices && state.devices.length === 0) {
      text = 'No devices yet. Install the collector on a machine where you use a coding agent, approve it with Purdue Hackers ID, and usage shows up here live.';
      showInstall = true;
    } else if (state.devices) {
      text =
        state.range === 'all'
          ? 'Your device is paired and waiting for its first usage. Use any supported agent and numbers appear here live.'
          : `No usage in ${RANGE_NAMES[state.range]}. Try a wider range, or use an agent and watch this page update live.`;
    }
  }
  notice.hidden = !text;
  $('#notice-text').textContent = text;
  slot.hidden = !showInstall;
}

function activeKeys() {
  return SERIES.map(([k]) => k).filter((k) => state.showCache || !k.startsWith('cache'));
}

let lastFlashDay = null;
function renderDays(flash) {
  const days = state.stats.by_day ?? [];
  if (flash.has('day')) lastFlashDay = utcDay(Date.now());
  const chart = $('#chart');
  if (chart.clientWidth > 0) {
    renderChart(chart, days, {
      showCache: state.showCache,
      flashDay: flash.has('day') ? lastFlashDay : null,
      onHover(d) {
        $('#readout').textContent = d
          ? `${dayLabel(d.day)}: ${SERIES.filter(([k]) => activeKeys().includes(k)).map(([k, label]) => `${label.toLowerCase()} ${compact(d[k] || 0)}`).join(', ')}, ${exact(d.requests || 0)} requests`
          : 'Hover a bar for that day.';
      },
    });
  }
  $('.legend').dataset.cache = state.showCache ? 'on' : 'off';
  $('#day-rows').replaceChildren(
    ...[...days].reverse().map((d) =>
      h('tr', {}, h('th', { scope: 'row' }, d.day), ...['input', 'output', 'cache_read', 'cache_write', 'requests'].map((k) => h('td', { class: 'num' }, exact(d[k] || 0)))),
    ),
  );
}

function renderBars(list, rows, label) {
  if (!rows?.length) {
    list.replaceChildren(h('li', {}, h('span', { class: 'empty' }, 'No data in this range.')));
    return;
  }
  const sorted = sortedByTotal(rows);
  const max = rowTotal(sorted[0]) || 1;
  list.replaceChildren(
    ...sorted.map((r) => {
      const total = rowTotal(r);
      const fill = h('span', { class: 'fill' });
      fill.style.setProperty('--w', `${Math.max(total ? 2 : 0, (total / max) * 100).toFixed(1)}%`);
      return h(
        'li',
        {},
        h('span', { class: 'name' }, label(r)),
        h('span', { class: 'val', title: `${exact(total)} tokens` }, compact(total)),
        h('span', { class: 'meter', 'aria-hidden': 'true' }, fill),
        h('span', { class: 'sub' }, `${exact(r.requests || 0)} ${r.requests === 1 ? 'request' : 'requests'}`),
      );
    }),
  );
}

function renderModels() {
  const rows = sortedByTotal(state.stats.by_model ?? []);
  const shown = state.allModels ? rows : rows.slice(0, MODEL_PREVIEW);
  const body = $('#model-rows');
  if (!rows.length) {
    body.replaceChildren(h('tr', {}, h('td', { colspan: 8, class: 'unknown' }, 'No data in this range.')));
  } else {
    body.replaceChildren(
      ...shown.map((r) => {
        const cost = estimateCost(r);
        return h(
          'tr',
          {},
          h('td', { class: 'model' }, r.model ?? 'unknown model', h('small', {}, r.provider ?? 'unknown provider')),
          h('td', {}, agentName(r.agent)),
          ...['input', 'output', 'cache_read', 'cache_write', 'requests'].map((k) => h('td', { class: 'num', title: exact(r[k] || 0) }, compact(r[k] || 0))),
          cost == null ? h('td', { class: 'num unknown' }, 'unknown') : h('td', { class: 'num', title: 'Estimate only' }, (cost > 0 && cost < 0.01 ? fmtUsd(cost) : `~${fmtUsd(cost)}`)),
        );
      }),
    );
  }
  const more = $('#model-more');
  more.hidden = rows.length <= MODEL_PREVIEW;
  more.textContent = state.allModels ? 'Show top 10' : `Show all ${rows.length} models`;

  let sum = 0;
  let unpriced = 0;
  for (const r of rows) {
    const c = estimateCost(r);
    if (c == null) unpriced++;
    else sum += c;
  }
  $('#cost-sum').textContent = rows.length
    ? `Estimated API-equivalent cost: ~${fmtUsd(sum)}${unpriced ? `, plus ${unpriced} model${unpriced > 1 ? 's' : ''} with unknown price` : ''}. Not a bill.`
    : '';
}

/* ---------- live usage ---------- */

function applyUsage(stats, ev) {
  if (ev.ts_ms < stats.since_ms) return;
  const add = (row) => {
    for (const k of ['input', 'output', 'cache_read', 'cache_write']) row[k] = (row[k] || 0) + (ev[k] || 0);
    row.requests = (row.requests || 0) + 1;
  };
  add(stats.totals);
  const day = utcDay(ev.ts_ms);
  let d = stats.by_day.find((x) => x.day === day);
  if (!d) {
    d = { day, input: 0, output: 0, cache_read: 0, cache_write: 0, requests: 0 };
    stats.by_day.push(d);
    stats.by_day.sort((a, b) => (a.day < b.day ? -1 : 1));
  }
  add(d);
  const upsert = (rows, match, make) => {
    let r = rows.find(match);
    if (!r) rows.push((r = make()));
    add(r);
  };
  upsert(stats.by_agent, (r) => r.agent === ev.agent, () => ({ agent: ev.agent }));
  upsert(
    stats.by_model,
    (r) => r.agent === ev.agent && r.provider === (ev.provider ?? null) && r.model === (ev.model ?? null),
    () => ({ agent: ev.agent, provider: ev.provider ?? null, model: ev.model ?? null }),
  );
}

const pendingUsage = [];
function queueUsage(ev) {
  pendingUsage.push(ev);
  if (state.timers.batch) return;
  state.timers.batch = setTimeout(() => {
    state.timers.batch = null;
    if (!state.stats) return pendingUsage.splice(0);
    const flash = new Set(['requests', 'day']);
    for (const ev of pendingUsage.splice(0)) {
      applyUsage(state.stats, ev);
      for (const k of ['input', 'output', 'cache_read', 'cache_write']) if (ev[k]) flash.add(k);
    }
    flash.add('total');
    renderStats(flash);
    clearTimeout(state.timers.trailing);
    state.timers.trailing = setTimeout(loadStats, TRAILING_REFETCH_MS);
  }, 150);
}

function touchDevice(ev) {
  const dev = state.devices?.find((d) => d.id === ev.id);
  if (!dev) {
    loadDevices();
    return;
  }
  dev.last_seen_ms = Math.max(dev.last_seen_ms || 0, ev.last_seen_ms || 0);
  tickTimes();
}

function setLive(mode) {
  els.live.hidden = false;
  els.live.dataset.state = mode;
  els.liveText.textContent = { live: 'Live', connecting: 'Connecting', reconnecting: 'Reconnecting', offline: 'Offline' }[mode];
}

function startLive() {
  stopLive();
  setLive('connecting');
  const es = new EventSource('/api/stream');
  state.es = es;
  es.addEventListener('open', () => {
    setLive('live');
    if (state.dropped) {
      state.dropped = false;
      loadStats();
      loadDevices();
    }
  });
  const parse = (fn) => (e) => {
    try {
      fn(JSON.parse(e.data));
    } catch {
      /* a malformed frame is not actionable */
    }
  };
  es.addEventListener('usage', parse(queueUsage));
  es.addEventListener('device', parse(touchDevice));
  es.addEventListener('error', () => {
    state.dropped = true;
    setLive(es.readyState === EventSource.CLOSED ? 'offline' : 'reconnecting');
    if (state.timers.probe) return;
    state.timers.probe = setTimeout(async () => {
      state.timers.probe = null;
      try {
        await api('/api/me');
        if (state.es === es && es.readyState === EventSource.CLOSED) startLive();
      } catch (err) {
        onAuthLost(err);
      }
    }, 3000);
  });
  state.timers.refresh = setInterval(() => {
    loadStats();
    loadDevices();
  }, REFRESH_MS);
  state.timers.tick = setInterval(tickTimes, 30 * 1000);
}

function stopLive() {
  state.es?.close();
  state.es = null;
  state.dropped = false;
  for (const k of ['refresh', 'tick']) clearInterval(state.timers[k]);
  for (const k of ['trailing', 'probe', 'batch']) {
    clearTimeout(state.timers[k]);
    state.timers[k] = null;
  }
  pendingUsage.length = 0;
}

/* ---------- devices ---------- */

async function loadDevices() {
  try {
    const { devices } = await api('/api/devices');
    state.devices = devices;
    setText($('#devices-error'), '');
    renderDevices();
    if (state.stats) renderNotice();
  } catch (err) {
    if (onAuthLost(err)) return;
    setText($('#devices-error'), `Could not load devices: ${err.message}`);
  }
}

function sourceBadge(src) {
  const label = `${agentName(src.agent)} ${src.state}`;
  const state = SOURCE_STATES.includes(src.state) ? src.state : 'none';
  const tip = [src.last_event_ms ? `Last event ${relTime(src.last_event_ms)}` : 'No events yet', src.detail].filter(Boolean).join('. ');
  return h('li', { class: `badge st-${state}`, title: tip }, label);
}

function renderDevices() {
  const devices = state.devices ?? [];
  $('#devices-empty').hidden = devices.length > 0;
  $('#devices').replaceChildren(
    ...devices.map((d) => {
      const name = d.nickname || d.name || 'Unnamed device';
      const input = h('input', { type: 'text', maxlength: 80, value: d.nickname || '', 'aria-label': `Nickname for ${name}`, placeholder: 'Use reported hostname' });
      const form = h('form', { class: 'device-nickname', hidden: true },
        h('label', {}, 'Device nickname', input),
        h('p', { class: 'fine' }, 'Leave empty to use the reported hostname.'),
        h('button', { class: 'btn small', type: 'submit' }, 'Save'),
        h('button', { class: 'btn small', type: 'button', onclick: () => { form.hidden = true; } }, 'Cancel'),
        h('p', { class: 'error', role: 'alert' }),
      );
      form.addEventListener('submit', async (event) => {
        event.preventDefault();
        const save = form.querySelector('[type=submit]');
        save.disabled = true;
        try {
          await api(`/api/devices/${encodeURIComponent(d.id)}`, { method: 'PATCH', body: { nickname: input.value } });
          await loadDevices();
        } catch (err) {
          if (!onAuthLost(err)) form.querySelector('.error').textContent = `Could not save nickname: ${err.message}`;
          save.disabled = false;
        }
      });
      const rename = h('button', { class: 'btn small', type: 'button', 'aria-label': `Edit nickname for ${name}`, onclick: () => { form.hidden = false; input.focus(); } }, 'Edit name');
      const revoke = h('button', { class: 'btn small', type: 'button', disabled: d.revoked }, d.revoked ? 'Revoked' : 'Revoke');
      revoke.setAttribute('aria-label', `Revoke ${name}`);
      revoke.addEventListener('click', () => deviceAction(d, false));
      const purge = h('button', { class: 'btn small danger-btn', type: 'button', 'aria-label': `Purge usage data of ${name}` }, 'Purge data');
      purge.addEventListener('click', () => deviceAction(d, true));
      return h(
        'li',
        { class: d.revoked ? 'device revoked' : 'device' },
        h(
          'div',
          {},
          h('h3', {}, name, ' ', d.revoked ? h('span', { class: 'badge st-revoked' }, 'revoked') : null),
          d.nickname && d.name ? h('p', { class: 'meta' }, `Reported hostname: ${d.name}`) : null,
          h('p', { class: 'meta' }, `${d.platform} · collector ${d.cli_version} · last seen `, h('time', { 'data-id': d.id }, relTime(d.last_seen_ms))),
          h('ul', { class: 'sources', 'aria-label': `Sources on ${name}` }, d.sources?.length ? d.sources.map(sourceBadge) : h('li', { class: 'badge st-none' }, 'no sources reported')),
          form,
        ),
        h('div', { class: 'actions' }, rename, revoke, purge),
      );
    }),
  );
}

function tickTimes() {
  for (const t of document.querySelectorAll('#devices time[data-id]')) {
    const dev = state.devices?.find((d) => d.id === t.dataset.id);
    if (dev) t.textContent = relTime(dev.last_seen_ms);
  }
}

async function deviceAction(d, purge) {
  const name = d.nickname || d.name || 'Unnamed device';
  const ok = await confirmDialog(
    purge
      ? { title: `Purge data from ${name}?`, body: 'This revokes the device and permanently deletes every usage record it sent. Your totals will drop.', confirmLabel: 'Revoke and purge' }
      : { title: `Revoke ${name}?`, body: 'Its collector stops working immediately. Usage it already sent stays in your totals.', confirmLabel: 'Revoke device' },
  );
  if (!ok) return;
  try {
    await api(`/api/devices/${encodeURIComponent(d.id)}${purge ? '?purge=1' : ''}`, { method: 'DELETE' });
    toast(purge ? `Purged ${d.name}` : `Revoked ${d.name}`);
    await Promise.all([loadDevices(), purge ? loadStats() : null]);
    $('#devices-h').focus();
  } catch (err) {
    if (!onAuthLost(err)) toast(`Failed: ${err.message}`);
  }
}

/* ---------- settings ---------- */

async function saveSettings(e) {
  e.preventDefault();
  const msg = $('#settings-msg');
  const pub = $('#set-public').checked;
  const handle = $('#set-handle').value.trim();
  if (handle && !/^[a-z0-9_-]{2,32}$/.test(handle)) return setText(msg, 'Handle must be 2 to 32 characters: a-z, 0-9, hyphen, underscore.');
  if (pub && !handle && !state.me.user.handle) return setText(msg, 'Choose a handle to appear on the leaderboard.');
  const body = { public: pub };
  if (handle) body.handle = handle;
  try {
    state.me = await api('/api/me', { method: 'PATCH', body });
    $('#set-handle').value = state.me.user.handle ?? '';
    setText(msg, '');
    toast('Settings saved');
    loadLeaderboard();
  } catch (err) {
    if (!onAuthLost(err)) setText(msg, err.message);
  }
}

async function deleteAccount() {
  const ok = await confirmDialog({
    title: 'Delete your account?',
    body: 'This deletes your user, every device, all usage and all sessions. Collectors on your machines will stop working.',
    confirmLabel: 'Delete everything',
    phrase: 'delete my account',
  });
  if (!ok) return;
  try {
    await api('/api/me', { method: 'DELETE' });
    showSignedOut();
    loadLeaderboard();
    toast('Account deleted');
  } catch (err) {
    if (!onAuthLost(err)) toast(`Failed: ${err.message}`);
  }
}

async function logout() {
  try {
    await api('/auth/logout', { method: 'POST' });
  } catch (err) {
    if (!(err instanceof ApiError) || err.status !== 401) return toast(`Sign out failed: ${err.message}`);
  }
  showSignedOut();
  loadLeaderboard();
}

/* ---------- leaderboard ---------- */

async function loadLeaderboard() {
  const seq = ++leaderboardSeq;
  const status = $('#lb-status');
  status.textContent = 'Updating leaderboard…';
  try {
    const { entries } = await api(`/api/leaderboard?range=${state.lbRange}`);
    if (seq !== leaderboardSeq) return;
    const totals = entries.reduce((sum, entry) => ({
      total: sum.total + entry.total,
      input: sum.input + entry.input,
      output: sum.output + entry.output,
    }), { total: 0, input: 0, output: 0 });
    for (const [id, value] of Object.entries({ participants: entries.length, ...totals })) {
      const el = $(`#lb-${id}`);
      el.textContent = compact(value);
      el.title = exact(value);
    }
    status.textContent = `Updated ${new Date().toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}`;
    $('#lb-rows').replaceChildren(
      ...entries.map((e, i) =>
        h(
          'tr',
          { class: state.me?.user.handle === e.handle ? 'me' : null },
          h('td', { class: 'num' }, String(i + 1)),
          h('td', {}, e.handle, state.me?.user.handle === e.handle ? ' (you)' : ''),
          h('td', { class: 'num', title: exact(e.total) }, compact(e.total)),
          h('td', { class: 'num', title: exact(e.input) }, compact(e.input)),
          h('td', { class: 'num', title: exact(e.output) }, compact(e.output)),
        ),
      ),
    );
    if (!entries.length) $('#lb-rows').replaceChildren(h('tr', {}, h('td', { colspan: 5, class: 'unknown' }, 'No public entries in this range.')));
  } catch {
    if (seq !== leaderboardSeq) return;
    status.textContent = 'Could not load the leaderboard. It will retry automatically.';
    for (const id of ['participants', 'total', 'input', 'output']) {
      $(`#lb-${id}`).textContent = '—';
      $(`#lb-${id}`).removeAttribute('title');
    }
    $('#lb-rows').replaceChildren(h('tr', {}, h('td', { colspan: 5, class: 'unknown' }, 'Leaderboard unavailable.')));
  }
}

/* ---------- wiring ---------- */

function pressGroup(group, value) {
  for (const b of group.querySelectorAll('button')) b.setAttribute('aria-pressed', String(b.dataset.range === value));
}

function wire() {
  $('#ranges').addEventListener('click', (e) => {
    const b = e.target.closest('button[data-range]');
    if (!b || b.dataset.range === state.range) return;
    state.range = b.dataset.range;
    pressGroup($('#ranges'), state.range);
    loadStats();
  });
  $('#lb-ranges').addEventListener('click', (e) => {
    const b = e.target.closest('button[data-range]');
    if (!b) return;
    state.lbRange = b.dataset.range;
    pressGroup($('#lb-ranges'), state.lbRange);
    loadLeaderboard();
  });
  $('#show-cache').addEventListener('change', (e) => {
    state.showCache = e.target.checked;
    renderStats();
  });
  $('#model-more').addEventListener('click', () => {
    state.allModels = !state.allModels;
    renderModels();
  });
  $('#settings').addEventListener('submit', saveSettings);
  $('#delete-account').addEventListener('click', deleteAccount);
  $('#logout').addEventListener('click', logout);
  new ResizeObserver(() => state.stats && !els.dash.hidden && renderStats()).observe($('#chart'));
  setInterval(() => {
    if (document.visibilityState === 'visible') loadLeaderboard();
  }, REFRESH_MS);
}

async function init() {
  $('#public-board').append($('#leaderboard'));
  fillInstalls();
  wire();
  try {
    await showSignedIn(await api('/api/me'));
  } catch (err) {
    showSignedOut();
    if (!(err instanceof ApiError && err.status === 401)) {
      els.boot.hidden = false;
      els.boot.textContent = `Could not reach the server: ${err.message}`;
    }
  }
  loadLeaderboard();
}

init();
