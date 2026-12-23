import { api, ApiError } from './api.js';
import { $, h } from './dom.js';
import { renderChart, SERIES } from './chart.js';
import { agentName, compact, dayLabel, duration, exact, fmtUsd, relTime, rowTotal, utcDay } from './format.js';
import { heatReadout, renderHeatmap } from './heatmap.js';
import { cacheHitRatio, hourLabel, localHours, streaks, weekOverWeek } from './insights.js';
import { createStore } from './kit/kit.js';
import { estimateCost, loadPrices } from './pricing.js';
import { createProfile } from './profile.js';
import { avatar, confirmDialog, currentUser, fillInstalls, mountHeader, profileUrl, replay, setText, showProfileLink, toast } from './shell.js';
import { renderBars, sortedByTotal } from './views.js';

const RANGE_NAMES = { '24h': 'the last 24 hours', '7d': 'the last 7 days', '30d': 'the last 30 days', all: 'all time' };
const SOURCE_STATES = ['active', 'idle', 'unsupported', 'error', 'paused'];
const TABS = ['overview', 'stats', 'devices', 'settings'];
const MODEL_PREVIEW = 10;
const MODEL_BARS = 7;
const PICTURE_PX = 256;
const REFRESH_MS = 5 * 60 * 1000;
const TRAILING_REFETCH_MS = 30 * 1000;

const SERIES_INFO = {
  tokens: { note: 'Tokens you sent through your collectors.', unit: (n) => `${compact(n)} tokens` },
  github: { note: 'Your GitHub commits.', unit: (n) => `${exact(n)} ${n === 1 ? 'commit' : 'commits'}` },
  wakatime: { note: 'Coding time reported by your editor plugin.', unit: (s) => duration(s) },
};

const SETUP_KEY = 'phtt-setup';
const readSetup = () => {
  try { return { dismissed: false, ...JSON.parse(localStorage.getItem(SETUP_KEY) ?? '{}') }; } catch { return { dismissed: false }; }
};
const writeSetup = (v) => { try { localStorage.setItem(SETUP_KEY, JSON.stringify(v)); } catch { /* storage blocked */ } };

const state = {
  tour: undefined,
  me: null,
  range: '7d',
  stats: null,
  all: null,
  devices: null,
  activity: null,
  series: 'tokens',
  showCache: true,
  allModels: false,
  pricesUpdated: null,
  es: null,
  dropped: false,
  timers: {},
};
let statsSeq = 0;
const board = createStore();

/* ---------- auth ---------- */

function showSignedOut() {
  stopLive();
  state.me = null;
  $('#boot').hidden = true;
  $('#dash').hidden = true;
  $('#signed-out').hidden = false;
  mountHeader(null);
}

function onAuthLost(err) {
  if (err instanceof ApiError && err.status === 401) {
    showSignedOut();
    return true;
  }
  return false;
}

/* ---------- tabs ---------- */

function selectTab(name, { focus = false } = {}) {
  if (!TABS.includes(name)) name = 'overview';
  for (const t of TABS) {
    const tab = $(`#tab-${t}`);
    const on = t === name;
    tab.setAttribute('aria-selected', String(on));
    tab.tabIndex = on ? 0 : -1;
    $(`#panel-${t}`).hidden = !on;
    if (on && focus) tab.focus();
  }
  if (location.hash !== `#${name}`) history.replaceState(null, '', name === 'overview' ? location.pathname : `#${name}`);
  if (name === 'stats') requestAnimationFrame(() => renderStats());
  if (name === 'overview') {
    requestAnimationFrame(() => {
      const scroller = $('#panel-overview .heat-scroll');
      if (!scroller.dataset.placed) {
        scroller.scrollLeft = scroller.scrollWidth;
        scroller.dataset.placed = '1';
      }
    });
  }
}

function wireTabs() {
  const list = $('[role=tablist]');
  list.addEventListener('click', (e) => {
    const tab = e.target.closest('[role=tab]');
    if (tab) selectTab(tab.id.replace('tab-', ''));
  });
  list.addEventListener('keydown', (e) => {
    const i = TABS.findIndex((t) => $(`#tab-${t}`).getAttribute('aria-selected') === 'true');
    const next = { ArrowRight: i + 1, ArrowDown: i + 1, ArrowLeft: i - 1, ArrowUp: i - 1, Home: 0, End: TABS.length - 1 }[e.key];
    if (next == null) return;
    e.preventDefault();
    selectTab(TABS[(next + TABS.length) % TABS.length], { focus: true });
  });
  addEventListener('hashchange', () => selectTab(location.hash.slice(1)));
}

/* ---------- stats ---------- */

async function loadStats() {
  const seq = ++statsSeq;
  $('#totals').setAttribute('aria-busy', 'true');
  try {
    const [stats, all] = await Promise.all([api(`/api/stats?range=${encodeURIComponent(state.range)}`), api('/api/stats?range=all')]);
    if (seq !== statsSeq) return;
    state.stats = stats;
    state.all = all;
    setText($('#stats-error'), '');
    renderStats();
    renderGlance();
    drawHeat();
  } catch (err) {
    if (seq !== statsSeq || onAuthLost(err)) return;
    setText($('#stats-error'), `Could not load usage: ${err.message}`);
  } finally {
    if (seq === statsSeq) $('#totals').setAttribute('aria-busy', 'false');
  }
}

function renderStats(flash = new Set()) {
  const s = state.stats;
  if (!s) return;
  const t = s.totals;
  const values = { total: rowTotal(t), input: t.input || 0, output: t.output || 0, cache_read: t.cache_read || 0, cache_write: t.cache_write || 0, requests: t.requests || 0 };
  for (const [key, value] of Object.entries(values)) {
    const cell = $(`#totals [data-key="${key}"]`);
    const v = $('.v', cell);
    v.textContent = compact(value);
    v.title = exact(value);
    v.setAttribute('aria-hidden', 'true');
    $('.x', cell).textContent = exact(value);
    if (flash.has(key)) replay(v);
  }
  $('#totals [data-key="output"] .v').title = t.reasoning ? `${exact(values.output)}, including ${exact(t.reasoning)} reasoning tokens` : exact(values.output);
  ['input', 'output', 'cache_read', 'cache_write'].forEach((k, i) => $('#split').children[i].style.setProperty('--v', values[k] / (values.total || 1)));

  renderNotice();
  renderInsights();
  renderDays(flash);
  renderHours();
  renderBars($('#model-bars'), sortedByTotal(s.by_model ?? []).slice(0, MODEL_BARS), (r) => r.model ?? 'unknown model');
  renderBars($('#by-agent'), s.by_agent, (r) => agentName(r.agent));
  renderBars($('#by-host'), s.by_host, (r) => r.host ?? 'None, standalone');
  renderModels();
}

function renderNotice() {
  const notice = $('#notice');
  const slot = $('[data-install]', notice);
  let text = '';
  let showInstall = false;
  if (state.all && state.all.totals.requests === 0 && state.devices) {
    if (state.devices.length === 0) {
      text = 'No devices yet. Install the collector on a machine where you use a coding agent, approve it with Purdue Hackers ID, and usage shows up here live.';
      showInstall = true;
    } else {
      text = 'Your device is paired and waiting for its first usage. Use any supported agent and numbers appear here live.';
    }
  }
  notice.hidden = !text || (state.tour !== null && state.tour !== undefined);
  $('#notice-text').textContent = text;
  slot.hidden = !showInstall;
}

/* ---------- setup tour ---------- */

const TOUR = [
  { id: 'install', tab: 'devices', target: '#devices-panel', title: 'Install the collector', text: 'Copy a command from the highlighted box, run it on a machine where you use a coding agent, then approve the device with Purdue Hackers ID. The install commands are in the highlighted box, and your device appears there.' },
  { id: 'github', tab: 'settings', target: '#github-block', title: 'Link your GitHub account', text: 'Type your username in the highlighted box. Commits and pushes then show in the live feed. Only the kind of event, a count and the time are kept.' },
  { id: 'coding', tab: 'settings', target: '.coding', title: 'Add the editor plugin', text: 'Coding time comes from the WakaTime plugin in your editor, which you install yourself. Follow the highlighted steps, then accept its data with the button below or the switch.', coding: true },
  { id: 'board', tab: 'settings', target: '#settings', title: 'Join the leaderboard', text: 'Turn on the switch, pick a handle and save. Only your handle and totals are public.' },
  { id: 'explore', tab: 'overview', target: '#you', title: 'Look around', text: 'Overview shows your rank, live activity and calendar. Stats breaks down your tokens, Devices lists your machines. The leaderboard is on the home page.' },
];

function tourDone(id) {
  const me = state.me?.user;
  const gh = state.activity?.github?.link;
  const wk = state.activity?.wakatime?.link;
  if (id === 'install') return (state.devices?.length ?? 0) > 0 ? `${state.devices.length} paired` : '';
  if (id === 'github') return gh ? `Linked @${gh.account}` : '';
  if (id === 'coding') return wk?.enabled ? (wk.synced_ms ? `Accepting. Last heartbeat ${relTime(wk.synced_ms)}.` : 'Accepting. Waiting for the editor plugin.') : '';
  if (id === 'board') return me?.public && me?.handle ? `On the board as ${me.handle}` : '';
  return '';
}

function renderSetup() {
  if (!state.devices || !state.activity) return;
  if (state.tour === undefined) {
    const saved = readSetup();
    const first = TOUR.findIndex((t) => t.id !== 'explore' && !tourDone(t.id));
    state.tour = saved.dismissed || first < 0 ? null : first;
    if (state.tour !== null) goStep(state.tour);
  }
  drawTour();
}

function goStep(i) {
  state.tour = Math.max(0, Math.min(TOUR.length - 1, i));
  const step = TOUR[state.tour];
  selectTab(step.tab);
  if (step.coding) $('.coding .howto').open = true;
  drawTour();
  requestAnimationFrame(() => $(step.target)?.scrollIntoView({ block: 'start', behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' }));
}

function drawTour() {
  for (const el of document.querySelectorAll('.tour-target')) el.classList.remove('tour-target');
  const card = $('#tour');
  const on = state.tour !== null && state.tour !== undefined;
  card.hidden = !on;
  document.body.classList.toggle('touring', on);
  renderNotice();
  if (!on) return;
  const step = TOUR[state.tour];
  $(step.target)?.classList.add('tour-target');
  $('#tour-count').textContent = `Step ${state.tour + 1} of ${TOUR.length}`;
  $('#tour-title').textContent = step.title;
  $('#tour-text').textContent = step.text;
  $('#tour-coding').hidden = !step.coding || !!tourDone('coding');
  const done = tourDone(step.id);
  const status = $('#tour-status');
  status.textContent = done || (step.id === 'install' ? 'Waiting for a device. This updates by itself.' : '');
  status.dataset.done = String(!!done);
  $('#tour-back').hidden = state.tour === 0;
  const last = state.tour === TOUR.length - 1;
  $('#tour-next').textContent = last ? 'Finish' : done ? 'Next' : 'Skip';
}

function closeTour(forever) {
  state.tour = null;
  if (forever) writeSetup({ ...readSetup(), dismissed: true });
  drawTour();
}

function wireSetup() {
  $('#tour-back').addEventListener('click', () => goStep(state.tour - 1));
  $('#tour-next').addEventListener('click', () => (state.tour === TOUR.length - 1 ? closeTour(true) : goStep(state.tour + 1)));
  $('#tour-close').addEventListener('click', () => closeTour(true));
  $('#tour-coding-on').addEventListener('click', async () => {
    try {
      await api('/api/coding', { method: 'PATCH', body: { enabled: true } });
      await loadActivity();
      toast('Accepting coding time');
    } catch (err) {
      if (!onAuthLost(err)) setText($('#tour-status'), err.message);
    }
  });
  $('#setup-reopen').addEventListener('click', () => {
    writeSetup({ ...readSetup(), dismissed: false });
    goStep(0);
  });
}

/* ---------- overview tiles ---------- */

function setTile(key, value, sub, title) {
  const cell = $(`#glance [data-key="${key}"]`);
  $('.v', cell).textContent = value;
  $('.v', cell).title = title ?? '';
  $('.sub', cell).textContent = sub ?? '';
}

function renderGlance() {
  const days = state.all?.by_day ?? [];
  const today = days.find((d) => d.day === utcDay(Date.now()));
  const { thisWeek, change } = weekOverWeek(days);
  const { current, longest } = streaks(days);
  setTile('week', compact(thisWeek), change == null ? '' : `${change >= 0 ? '+' : ''}${Math.round(change * 100)}% on the week before`, exact(thisWeek));
  setTile('today', compact(today ? rowTotal(today) : 0), `${exact(today?.requests || 0)} requests`, exact(today ? rowTotal(today) : 0));
  setTile('streak', `${current} ${current === 1 ? 'day' : 'days'}`, current && current === longest ? 'your longest yet' : `longest ${longest} days`);
}

const myRow = () => state.me?.user.public && board.s.rows.find((r) => r.handle === state.me.user.handle);

function renderIdentity() {
  const { name, handle, public: shown, picture } = state.me.user;
  const label = name || handle || 'Your dashboard';
  $('#p-name').textContent = label;
  for (const el of ['#p-avatar', '#pic-preview', '#who-avatar']) $(el).replaceChildren(avatar(label, picture));
  const custom = !!picture?.startsWith('/api/public/picture/');
  $('#pic-remove').hidden = !custom;
  $('#pic-label').textContent = custom ? 'Change picture' : 'Upload picture';
  $('#p-line').textContent = handle ? (shown ? handle : `${handle}, hidden`) : 'Not on the leaderboard';
}

/* ---------- insights ---------- */

function renderInsights() {
  const s = state.stats;
  const ratio = cacheHitRatio(s.totals);
  $('#in-cache').textContent = ratio == null ? '-' : `${Math.round(ratio * 100)}%`;

  const { thisWeek, lastWeek, change } = weekOverWeek(state.all?.by_day ?? []);
  $('#in-week').textContent = change == null ? compact(thisWeek) : `${change >= 0 ? '+' : ''}${Math.round(change * 100)}%`;
  $('#in-week-sub').textContent = `${compact(thisWeek)} against ${compact(lastWeek)}`;

  let sum = 0;
  let unpriced = 0;
  for (const r of s.by_model ?? []) {
    const c = estimateCost(r);
    if (c == null) unpriced++;
    else sum += c;
  }
  $('#in-cost').textContent = s.by_model?.length > unpriced ? `~${fmtUsd(sum)}` : '-';
  $('#in-cost-sub').textContent = unpriced ? `${unpriced} model${unpriced > 1 ? 's' : ''} not priced` : 'at list prices, not a bill';
}

function renderHours() {
  const hours = localHours(state.stats.by_hour);
  const max = Math.max(1, ...hours.map((x) => x.requests));
  const peak = hours.reduce((a, b) => (b.requests > a.requests ? b : a));
  $('#hours-note').textContent = peak.requests ? `Around ${hourLabel(peak.hour)}, your time` : 'No usage in this range.';
  $('#hours').replaceChildren(
    ...hours.map((x) => {
      const bar = h('span', { class: 'bar' });
      bar.style.setProperty('--h', `${x.requests ? Math.max(4, (x.requests / max) * 100).toFixed(1) : 0}%`);
      return h('div', { class: x === peak && x.requests ? 'hour peak' : 'hour', title: `${hourLabel(x.hour)}: ${exact(x.requests)} requests` }, bar, h('span', { class: 'tick' }, x.hour % 6 === 0 ? hourLabel(x.hour) : ''));
    }),
  );
}

/* ---------- chart, bars, models ---------- */

const activeKeys = () => SERIES.map(([k]) => k).filter((k) => state.showCache || !k.startsWith('cache'));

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
          : 'Days are UTC. Hover a bar for its numbers.';
      },
    });
  }
  $('#day-rows').replaceChildren(
    ...[...days].reverse().map((d) =>
      h('tr', {}, h('th', { scope: 'row' }, d.day), ...['input', 'output', 'cache_read', 'cache_write', 'requests'].map((k) => h('td', { class: 'num' }, exact(d[k] || 0)))),
    ),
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
          cost == null ? h('td', { class: 'num unknown' }, 'unknown') : h('td', { class: 'num', title: 'Estimate only' }, cost > 0 && cost < 0.01 ? fmtUsd(cost) : `~${fmtUsd(cost)}`),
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
    ? `OpenRouter estimate${state.pricesUpdated ? ` (rates updated ${new Date(state.pricesUpdated).toLocaleDateString()})` : ''}: ${rows.length > unpriced ? `~${fmtUsd(sum)}` : 'unavailable'}${unpriced ? `, ${unpriced} model${unpriced > 1 ? 's' : ''} with unknown price` : ''}. Not a bill.`
    : '';
}

/* ---------- heatmap ---------- */

function seriesDays() {
  if (state.series === 'tokens') return (state.all?.by_day ?? []).map((d) => ({ day: d.day, value: rowTotal(d) }));
  return state.activity?.[state.series]?.days ?? [];
}

function drawHeat() {
  const info = SERIES_INFO[state.series];
  const link = state.activity?.[state.series]?.link;
  $('#heat-note').textContent = info.note;
  const readout = $('#heat-readout');
  const total = renderHeatmap($('#heat'), seriesDays(), {
    describe: (sum) => `${info.note} ${info.unit(sum)} in the last year.`,
    onHover: (c) => (readout.textContent = heatReadout(c, info.unit)),
  });
  readout.textContent = `${info.unit(total)} in the last year`;
  $('#heat-help').textContent =
    state.series === 'tokens' || link ? '' : 'Not linked yet. Add it in Settings and the first sync takes a minute or so.';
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
  upsert(stats.by_model, (r) => r.agent === ev.agent && r.provider === (ev.provider ?? null) && r.model === (ev.model ?? null), () => ({ agent: ev.agent, provider: ev.provider ?? null, model: ev.model ?? null }));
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
      if (state.all) applyUsage(state.all, ev);
      for (const k of ['input', 'output', 'cache_read', 'cache_write']) if (ev[k]) flash.add(k);
    }
    flash.add('total');
    renderStats(flash);
    renderGlance();
    drawHeat();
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
  const el = $('#live');
  el.hidden = false;
  el.dataset.state = mode;
  $('#live-text').textContent = { live: 'Live', connecting: 'Connecting', reconnecting: 'Reconnecting', offline: 'Offline' }[mode];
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
    loadActivity();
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
  $('#live').hidden = true;
}

/* ---------- devices ---------- */

async function loadDevices() {
  try {
    const { devices } = await api('/api/devices');
    state.devices = devices;
    setText($('#devices-error'), '');
    // A refresh must not close a menu or drop a half-typed name.
    if (!$('#devices .manage[open], #devices form:not([hidden])')) renderDevices();
    renderNotice();
    renderSetup();
  } catch (err) {
    if (onAuthLost(err)) return;
    setText($('#devices-error'), `Could not load devices: ${err.message}`);
  }
}

function sourceBadge(src) {
  const label = `${agentName(src.agent)} ${src.state}`;
  const st = SOURCE_STATES.includes(src.state) ? src.state : 'none';
  const tip = [src.last_event_ms ? `Last event ${relTime(src.last_event_ms)}` : 'No events yet', src.detail].filter(Boolean).join('. ');
  return h('li', { class: `badge st-${st}`, title: tip }, label);
}

function renderDevices() {
  const devices = state.devices ?? [];
  $('#devices-empty').hidden = devices.length > 0;
  $('#add-device').hidden = !devices.length;
  $('#devices').replaceChildren(
    ...devices.map((d) => {
      const name = d.nickname || d.name || 'Unnamed device';
      const input = h('input', { type: 'text', maxlength: 80, value: d.nickname || '', 'aria-label': `Nickname for ${name}`, placeholder: 'Use reported hostname' });
      const form = h('form', { class: 'device-nickname', hidden: true },
        h('label', {}, 'Device nickname', input),
        h('p', { class: 'fine' }, 'Leave empty to use the hostname.'),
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
          form.hidden = true;
          await loadDevices();
        } catch (err) {
          if (!onAuthLost(err)) form.querySelector('.error').textContent = `Could not save nickname: ${err.message}`;
          save.disabled = false;
        }
      });
      const rename = h('button', { class: null, type: 'button', 'aria-label': `Edit nickname for ${name}`, onclick: () => { manage.open = false; form.hidden = false; input.focus(); } }, 'Rename');
      const revoke = h('button', { class: null, type: 'button', disabled: d.revoked }, d.revoked ? 'Already revoked' : 'Revoke access');
      revoke.setAttribute('aria-label', `Revoke ${name}`);
      revoke.addEventListener('click', () => deviceAction(d, false));
      const purge = h('button', { class: 'danger-item', type: 'button', 'aria-label': `Purge usage data of ${name}` }, 'Purge data');
      purge.addEventListener('click', () => deviceAction(d, true));
      const manage = h('details', { class: 'manage' }, h('summary', { class: 'btn', 'aria-label': `Manage ${name}` }, 'Manage'), h('div', { class: 'menu' }, rename, revoke, purge));
      return h(
        'li',
        { class: d.revoked ? 'device revoked' : 'device' },
        h('div', {},
          h('h3', {}, name, ' ', d.revoked ? h('span', { class: 'badge st-revoked' }, 'revoked') : null),
          d.nickname && d.name ? h('p', { class: 'meta' }, d.name) : null,
          h('p', { class: 'meta' }, `${d.platform}, collector ${d.cli_version}, last seen `, h('time', { 'data-id': d.id }, relTime(d.last_seen_ms))),
          h('ul', { class: 'sources', 'aria-label': `Sources on ${name}` }, d.sources?.length ? d.sources.map(sourceBadge) : h('li', { class: 'badge st-none' }, 'no sources reported')),
          form,
        ),
        manage,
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
  for (const el of document.querySelectorAll('#devices .manage[open]')) el.open = false;
  try {
    await api(`/api/devices/${encodeURIComponent(d.id)}${purge ? '?purge=1' : ''}`, { method: 'DELETE' });
    toast(purge ? `Purged ${d.name}` : `Revoked ${d.name}`);
    await Promise.all([loadDevices(), purge ? loadStats() : null]);
    $('#devices-h').focus();
  } catch (err) {
    if (!onAuthLost(err)) toast(`Failed: ${err.message}`);
  }
}

/* ---------- settings and linked accounts ---------- */

async function loadActivity() {
  try {
    state.activity = await api('/api/activity');
    renderLinks();
    renderSetup();
    drawHeat();
  } catch (err) {
    onAuthLost(err);
  }
}

function linkStatus(link) {
  if (!link) return null;
  const when = link.synced_ms ? `Synced ${relTime(link.synced_ms)}.` : 'Waiting for the first sync.';
  return link.error ? `${link.error}. ${when}` : when;
}

function renderLinks() {
  const gh = state.activity?.github;
  const link = gh?.link;
  $('#github-linked').hidden = !link;
  $('#github-form').hidden = !!link;
  if (link) {
    const name = $('#github-name');
    name.textContent = `@${link.account}`;
    name.href = `https://github.com/${encodeURIComponent(link.account)}`;
    $('#github-status').textContent = linkStatus(link);
  }
  $('#set-github').disabled = gh ? !gh.configured : false;
  $('#github-help').textContent = link
    ? 'Commits, pull requests and reviews show up within a couple of minutes. Repo names and messages are never kept.'
    : gh && !gh.configured
      ? 'GitHub tracking is not enabled on this server yet.'
      : 'Shows your public commits, pull requests and reviews. Repo names and messages are never kept. Usernames are self-reported and the first claim wins.';
  renderCoding();
  renderSetup();
}

function renderCoding() {
  const link = state.activity?.wakatime?.link;
  const on = link?.enabled === true;
  $('#coding-enabled').checked = on;
  $('#coding-help').textContent = on
    ? link.synced_ms
      ? `Last heartbeat ${relTime(link.synced_ms)}.`
      : 'On. Waiting for the first heartbeat from your plugin.'
    : 'Needs the WakaTime plugin. Only the time of each heartbeat is kept, never file names or projects.';
}

async function setCodingEnabled(e) {
  try {
    await api('/api/coding', { method: 'PATCH', body: { enabled: e.target.checked } });
    setText($('#coding-msg'), '');
    toast(e.target.checked ? 'Accepting coding time' : 'Coding time off');
  } catch (err) {
    if (!onAuthLost(err)) setText($('#coding-msg'), err.message);
  }
  await loadActivity();
}

async function patchMe(body) {
  state.me = await api('/api/me', { method: 'PATCH', body });
  renderSetup();
  renderIdentity();
  fillProfileForm();
  $('#set-github').value = '';
  setText($('#settings-msg'), '');
  setText($('#github-msg'), '');
  board.setRange(board.s.range); // refetch, so joining or renaming shows at once
  await loadActivity();
}

/** Reads any image the browser can open as a centred square. Redrawing it also drops location data. */
async function squarePicture(file) {
  const image = await createImageBitmap(file);
  const side = Math.min(image.width, image.height);
  const canvas = h('canvas', { width: PICTURE_PX, height: PICTURE_PX });
  const ctx = canvas.getContext('2d');
  ctx.imageSmoothingQuality = 'high';
  ctx.drawImage(image, (image.width - side) / 2, (image.height - side) / 2, side, side, 0, 0, PICTURE_PX, PICTURE_PX);
  image.close();
  // Browsers that cannot write WebP hand back a PNG, which the server takes too.
  return new Promise((ok, fail) => canvas.toBlob((blob) => (blob ? ok(blob) : fail(new Error('empty'))), 'image/webp', 0.9));
}

async function changePicture(request, done) {
  setText($('#pic-msg'), '');
  try {
    state.me = await request();
    renderIdentity();
    board.setRange(board.s.range);
    toast(done);
  } catch (err) {
    if (!onAuthLost(err)) setText($('#pic-msg'), err.message);
  }
}

function pickPicture(e) {
  const file = e.target.files[0];
  e.target.value = ''; // so the same file can be picked again
  if (!file) return;
  changePicture(async () => {
    const body = await squarePicture(file).catch(() => {
      throw new Error('That file is not a picture this browser can open. Try a PNG or JPEG.');
    });
    return api('/api/me/picture', { method: 'PUT', body });
  }, 'Picture updated');
}

/** Save stays off until something differs from what the server has. */
function syncSave() {
  const { handle, public: shown } = state.me.user;
  $('#settings-save').disabled = $('#set-handle').value.trim() === (handle ?? '') && $('#set-public').checked === !!shown;
}

function fillProfileForm() {
  $('#set-public').checked = !!state.me.user.public;
  $('#set-handle').value = state.me.user.handle ?? '';
  const { handle } = state.me.user;
  $('#customize').hidden = !handle;
  if (handle) $('#customize').href = `${profileUrl(handle)}#customize`;
  $('#customize-help').textContent = handle ? 'Choose who can see it, then set your bio, color, sections and badges.' : 'Save a handle to get one.';
  showProfileLink(state.me.user);
  syncSave();
}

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
    await patchMe(body);
    toast('Profile saved');
  } catch (err) {
    if (!onAuthLost(err)) setText(msg, err.message);
  }
}

async function linkGithub(e) {
  e.preventDefault();
  const github = $('#set-github').value.trim();
  if (!github) return setText($('#github-msg'), 'Type your GitHub username.');
  try {
    await patchMe({ github });
    toast('GitHub linked');
  } catch (err) {
    if (!onAuthLost(err)) setText($('#github-msg'), err.message);
  }
}

async function unlinkGithub() {
  try {
    await patchMe({ github: '' });
    toast('GitHub removed');
  } catch (err) {
    if (!onAuthLost(err)) setText($('#github-msg'), err.message);
  }
}

async function deleteAccount() {
  const ok = await confirmDialog({
    title: 'Delete your account?',
    body: 'This deletes your user, every device, all usage, linked accounts and all sessions. Collectors on your machines will stop working.',
    confirmLabel: 'Delete everything',
    phrase: 'delete my account',
  });
  if (!ok) return;
  try {
    await api('/api/me', { method: 'DELETE' });
    showSignedOut();
    toast('Account deleted');
  } catch (err) {
    if (!onAuthLost(err)) toast(`Failed: ${err.message}`);
  }
}

/* ---------- wiring ---------- */

function pressGroup(group, value, attr = 'range') {
  for (const b of group.querySelectorAll('button')) b.setAttribute('aria-pressed', String(b.dataset[attr] === value));
}

function wire() {
  wireTabs();
  $('#ranges').addEventListener('click', (e) => {
    const b = e.target.closest('button[data-range]');
    if (!b || b.dataset.range === state.range) return;
    state.range = b.dataset.range;
    pressGroup($('#ranges'), state.range);
    loadStats();
  });
  $('#heat-series').addEventListener('click', (e) => {
    const b = e.target.closest('button[data-series]');
    if (!b || b.dataset.series === state.series) return;
    state.series = b.dataset.series;
    pressGroup($('#heat-series'), state.series, 'series');
    drawHeat();
  });
  $('#show-cache').addEventListener('change', (e) => {
    state.showCache = e.target.checked;
    renderStats();
  });
  $('#model-more').addEventListener('click', () => {
    state.allModels = !state.allModels;
    renderModels();
  });
  document.addEventListener('click', (e) => {
    for (const el of document.querySelectorAll('.manage[open]')) if (!el.contains(e.target)) el.open = false;
  });
  $('#settings').addEventListener('submit', saveSettings);
  $('#settings').addEventListener('input', syncSave);
  $('#pic-file').addEventListener('change', pickPicture);
  $('#pic-remove').addEventListener('click', () => changePicture(() => api('/api/me/picture', { method: 'DELETE' }), 'Picture removed'));
  wireSetup();
  $('#unlink-github').addEventListener('click', unlinkGithub);
  $('#github-form').addEventListener('submit', linkGithub);
  $('#coding-enabled').addEventListener('change', setCodingEnabled);
  $('#delete-account').addEventListener('click', deleteAccount);
  new ResizeObserver(() => state.stats && !$('#panel-stats').hidden && renderStats()).observe($('#chart'));
}

async function init() {
  fillInstalls();
  let me;
  try {
    me = await currentUser();
  } catch (err) {
    $('#boot').hidden = true;
    setText($('#boot-error'), `Could not reach the server: ${err.message}`);
    return;
  }
  mountHeader(me, { onSignOut: () => location.assign('/') });
  $('#boot').hidden = true;
  if (!me) {
    $('#signed-out').hidden = false;
    return;
  }
  state.me = me;
  $('#dash').hidden = false;
  renderIdentity();
  fillProfileForm();
  wire();

  const profile = createProfile();
  $('#you-slot').replaceWith(profile.el);
  $('#recent-slot').replaceWith(profile.recent);
  board.subscribe((s) => {
    profile.update(s, myRow(), state.me.user);
  });
  board.start();
  selectTab(location.hash.slice(1));

  const refreshPrices = async () => {
    try {
      state.pricesUpdated = await loadPrices();
      if (state.stats) renderStats();
    } catch {
      return;
    }
  };
  await Promise.all([loadStats(), loadDevices(), loadActivity(), refreshPrices()]);
  setInterval(() => document.visibilityState === 'visible' && refreshPrices(), REFRESH_MS);
  // While the guide is open it follows pairing and heartbeats as they happen.
  setInterval(() => document.visibilityState === 'visible' && state.tour !== null && state.tour !== undefined && (loadDevices(), loadActivity()), 10_000);
  startLive();
}

init();
