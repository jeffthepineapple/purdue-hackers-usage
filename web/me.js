import { api, ApiError } from './api.js';
import { $, h } from './dom.js';
import { renderChart, SERIES } from './chart.js';
import { agentName, compact, dayLabel, duration, exact, fmtUsd, relTime, rowTotal, utcDay } from './format.js';
import { heatReadout, renderHeatmap } from './heatmap.js';
import { cacheHitRatio, hourLabel, localHours, streaks, weekOverWeek } from './insights.js';
import { createLiveBoard } from './liveboard.js';
import { estimateCost, loadPrices } from './pricing.js';
import { confirmDialog, currentUser, fillInstalls, mountHeader, replay, setText, toast } from './shell.js';
import { createLeaderboard, renderBars, sortedByTotal } from './views.js';

const RANGE_NAMES = { '24h': 'the last 24 hours', '7d': 'the last 7 days', '30d': 'the last 30 days', all: 'all time' };
const BOARD_RANGE_NAMES = { '7d': '7 days', '30d': '30 days', all: 'all time' };
const SOURCE_STATES = ['active', 'idle', 'unsupported', 'error', 'paused'];
const TABS = ['overview', 'stats', 'devices', 'settings'];
const MODEL_PREVIEW = 10;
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
  ranks: null,
  series: 'tokens',
  showCache: true,
  allModels: false,
  pricesUpdated: null,
  es: null,
  dropped: false,
  timers: {},
};
let statsSeq = 0;
let board;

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
  if (name === 'stats') {
    requestAnimationFrame(() => {
      renderStats();
      const scroller = $('#panel-stats .heat-scroll');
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
    const next = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: TABS.length - 1 }[e.key];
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
    if (flash.has(key)) replay(cell);
  }
  const sub = $('#totals [data-key="output"] .sub');
  sub.textContent = t.reasoning ? `incl. ${compact(t.reasoning)} reasoning` : '';
  sub.title = t.reasoning ? `${exact(t.reasoning)} reasoning tokens, already counted in output` : '';

  renderNotice();
  renderInsights();
  renderDays(flash);
  renderHours();
  renderBars($('#by-agent'), s.by_agent, (r) => agentName(r.agent));
  renderBars($('#by-host'), s.by_host, (r) => r.host ?? 'Standalone (no host app)');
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
  { id: 'github', tab: 'settings', target: '#github-block', title: 'Link your GitHub account', text: 'Type your username in the highlighted box. Commits and pushes then show on the live board. Only the kind of event, a count and the time are kept.' },
  { id: 'coding', tab: 'settings', target: '.coding', title: 'Add the editor plugin', text: 'Coding time comes from the WakaTime plugin in your editor, which you install yourself. Follow the highlighted steps, then accept its data with the button below or the checkbox.', coding: true },
  { id: 'board', tab: 'settings', target: '#settings', title: 'Join the leaderboard', text: 'Tick the box, pick a handle and save. Only your handle and totals are public.' },
  { id: 'explore', tab: 'overview', target: '#board-slot', title: 'Look around', text: 'This is the leaderboard. Rank by tokens, coding time or commits. My stats has your heatmap and models, Devices lists your machines.' },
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
  setTile('week', compact(thisWeek), change == null ? 'no earlier week' : `${change >= 0 ? '+' : ''}${Math.round(change * 100)}% vs last week`, exact(thisWeek));
  setTile('today', compact(today ? rowTotal(today) : 0), `${exact(today?.requests || 0)} requests`, exact(today ? rowTotal(today) : 0));
  setTile('streak', `${current} ${current === 1 ? 'day' : 'days'}`, `longest ${longest}`);
  renderRank();
}

function renderRank() {
  const label = $('#glance [data-key="rank"] dt');
  if (!state.ranks) return setTile('rank', '—', '');
  const { entries, range } = state.ranks;
  label.textContent = `Rank, ${BOARD_RANGE_NAMES[range]}`;
  const handle = state.me?.user.handle;
  const i = state.me?.user.public && handle ? entries.findIndex((e) => e.handle === handle) : -1;
  if (i >= 0) setTile('rank', `#${i + 1}`, `of ${entries.length}`);
  else if (!state.me?.user.public) setTile('rank', '—', 'Join in Settings');
  else setTile('rank', '—', 'No usage in range');
}

/* ---------- insights ---------- */

function renderInsights() {
  const s = state.stats;
  const ratio = cacheHitRatio(s.totals);
  $('#in-cache').textContent = ratio == null ? '—' : `${Math.round(ratio * 100)}%`;
  $('#in-cache-sub').textContent = ratio == null ? 'No prompt tokens in range.' : 'Prompt tokens served from cache.';

  const { thisWeek, lastWeek, change } = weekOverWeek(state.all?.by_day ?? []);
  $('#in-week').textContent = change == null ? compact(thisWeek) : `${change >= 0 ? '+' : ''}${Math.round(change * 100)}%`;
  $('#in-week-sub').textContent = `${compact(thisWeek)} this week, ${compact(lastWeek)} last week.`;

  const { longest } = streaks(state.all?.by_day ?? []);
  $('#in-streak').textContent = `${longest} ${longest === 1 ? 'day' : 'days'}`;
  $('#in-streak-sub').textContent = 'Days in a row with usage, all time.';

  let sum = 0;
  let unpriced = 0;
  for (const r of s.by_model ?? []) {
    const c = estimateCost(r);
    if (c == null) unpriced++;
    else sum += c;
  }
  $('#in-cost').textContent = s.by_model?.length > unpriced ? `~${fmtUsd(sum)}` : '—';
  $('#in-cost-sub').textContent = unpriced ? `${unpriced} model${unpriced > 1 ? 's' : ''} without a known price. Not a bill.` : 'OpenRouter prices. Not a bill.';
}

function renderHours() {
  const hours = localHours(state.stats.by_hour);
  const max = Math.max(1, ...hours.map((x) => x.requests));
  const peak = hours.reduce((a, b) => (b.requests > a.requests ? b : a));
  $('#hours-note').textContent = peak.requests ? `Busiest around ${hourLabel(peak.hour)}. Approximate across daylight saving.` : 'No usage in this range.';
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
  readout.textContent = `${info.unit(total)} in the last year. Hover a day.`;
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
  $('#live-text').textContent = { live: 'Your stream is live', connecting: 'Connecting', reconnecting: 'Reconnecting', offline: 'Offline' }[mode];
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
    renderDevices();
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
        h('div', {},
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
    ? 'Pushes, pull requests, reviews and issues show on the live board within a couple of minutes. Only the kind and time are kept, never repo names or messages.'
    : gh && !gh.configured
      ? 'GitHub tracking is not enabled on this server yet.'
      : 'Your public username. The server reads your daily commit counts and public events from GitHub. Self-reported, so anyone could claim any name, and the first claim wins.';
  renderCoding();
  renderSetup();
}

function renderCoding() {
  const link = state.activity?.wakatime?.link;
  const on = link?.enabled === true;
  $('#coding-enabled').checked = on;
  $('#coding-help').textContent = on
    ? link.synced_ms
      ? `Accepting. Last heartbeat from your editor ${relTime(link.synced_ms)}.`
      : 'Accepting. Waiting for the first heartbeat from your editor plugin.'
    : 'Off. Coding time needs the WakaTime plugin in your editor. This checkbox only lets the site keep what the plugin sends. Only the time of each heartbeat is kept. File names, projects and languages are dropped.';
}

async function setCodingEnabled(e) {
  try {
    await api('/api/coding', { method: 'PATCH', body: { enabled: e.target.checked } });
    toast(e.target.checked ? 'Accepting coding time' : 'Coding time off');
  } catch (err) {
    if (!onAuthLost(err)) setText($('#settings-msg'), err.message);
  }
  await loadActivity();
}

async function patchMe(body) {
  state.me = await api('/api/me', { method: 'PATCH', body });
  renderSetup();
  $('#set-handle').value = state.me.user.handle ?? '';
  $('#set-github').value = '';
  setText($('#settings-msg'), '');
  setText($('#github-msg'), '');
  board.refresh();
  renderRank();
  await loadActivity();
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
    toast('Settings saved');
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
  $('#settings').addEventListener('submit', saveSettings);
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
  $('#set-public').checked = !!me.user.public;
  $('#set-handle').value = me.user.handle ?? '';
  wire();

  const liveBoard = createLiveBoard({ myHandle: () => state.me?.user.handle ?? null, onData: () => board?.rerender() });
  $('#live-slot').replaceWith(liveBoard.el);
  board = createLeaderboard({
    myHandle: () => state.me?.user.handle ?? null,
    isLive: liveBoard.isActive,
    onRanks: (entries, range) => {
      state.ranks = { entries, range };
      renderRank();
    },
  });
  $('#board-slot').replaceWith(board.el);
  liveBoard.start();
  board.refresh();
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
