import { api } from './api.js';
import { $, h } from './dom.js';
import { renderChart, SERIES } from './chart.js';
import { compact, dayLabel, duration, exact, rowTotal } from './format.js';
import { heatReadout, renderHeatmap } from './heatmap.js';
import { currentUser, mountHeader } from './shell.js';
import { createLiveBoard } from './liveboard.js';
import { createLeaderboard, renderBars } from './views.js';

const SLOW_POLL_MS = 30 * 1000;

const SERIES_INFO = {
  github: {
    note: 'GitHub commits by members who opted in.',
    unit: (n) => `${exact(n)} ${n === 1 ? 'commit' : 'commits'}`,
  },
  wakatime: {
    note: 'Editor coding time by members who opted in.',
    unit: (s) => duration(s),
  },
  tokens: {
    note: 'Tokens used across every collector.',
    unit: (n) => `${compact(n)} tokens`,
  },
};

const state = { series: 'github', activity: null, all: null, month: null, showCache: true, me: null };

/* ---------- updoots ---------- */

function seriesDays() {
  if (state.series === 'tokens') return (state.all?.by_day ?? []).map((d) => ({ day: d.day, value: rowTotal(d) }));
  return state.activity?.[state.series]?.days ?? [];
}

function drawHeat() {
  const info = SERIES_INFO[state.series];
  $('#heat-note').textContent = info.note;
  const readout = $('#heat-readout');
  const total = renderHeatmap($('#heat'), seriesDays(), {
    describe: (sum) => `${info.note} ${info.unit(sum)} in the last year.`,
    onHover: (c) => (readout.textContent = heatReadout(c, info.unit)),
  });
  readout.textContent = `${info.unit(total)} in the last year. Hover a day.`;
  $('#heat-help').textContent =
    state.series === 'tokens'
      ? ''
      : 'Self-reported. Link GitHub or add the WakaTime editor plugin in your dashboard settings, and appear on the board by joining it there.';
}

async function loadActivity() {
  try {
    const [activity, all] = await Promise.all([api('/api/public/activity'), api('/api/public/summary?range=all')]);
    state.activity = activity;
    state.all = all;
    drawHeat();
  } catch {
    $('#heat-note').textContent = 'Could not load activity.';
  }
}

/* ---------- everyone, per day and by model ---------- */

function drawChart() {
  const days = state.month?.by_day ?? [];
  const keys = SERIES.map(([k]) => k).filter((k) => state.showCache || !k.startsWith('cache'));
  const chart = $('#chart');
  if (chart.clientWidth > 0) {
    renderChart(chart, days, {
      showCache: state.showCache,
      flashDay: null,
      onHover(d) {
        $('#readout').textContent = d
          ? `${dayLabel(d.day)}: ${SERIES.filter(([k]) => keys.includes(k)).map(([k, label]) => `${label.toLowerCase()} ${compact(d[k] || 0)}`).join(', ')}, ${exact(d.requests || 0)} requests`
          : 'Hover a bar for that day.';
      },
    });
  }
  $('.legend').dataset.cache = state.showCache ? 'on' : 'off';
}

async function loadMonth() {
  try {
    state.month = await api('/api/public/summary?range=30d');
    drawChart();
    $('#chart-note').textContent = `${exact(state.month.participants)} ${state.month.participants === 1 ? 'person has' : 'people have'} sent usage in the last 30 days.`;
    renderBars($('#by-model'), state.month.by_model.slice(0, 8), (r) => [r.model ?? 'unknown model', r.provider ? ` (${r.provider})` : ''].join(''));
  } catch {
    $('#chart-note').textContent = 'Could not load usage.';
  }
}

/* ---------- init ---------- */

function pickSeries(e) {
  const b = e.target.closest('button[data-series]');
  if (!b || b.dataset.series === state.series) return;
  state.series = b.dataset.series;
  for (const x of $('#heat-series').querySelectorAll('button')) x.setAttribute('aria-pressed', String(x === b));
  drawHeat();
}

async function init() {
  let board;
  const liveBoard = createLiveBoard({
    myHandle: () => state.me?.user.handle ?? null,
    onData: (live) => {
      board?.rerender();
    },
  });
  $('#live-slot').replaceWith(liveBoard.el);
  $('#stats-slot').append(liveBoard.el.querySelector('.live-stats'));
  board = createLeaderboard({ myHandle: () => state.me?.user.handle ?? null, isLive: liveBoard.isActive });
  $('#board-slot').replaceWith(board.el);
  $('#heat-series').addEventListener('click', pickSeries);
  $('#more').addEventListener('toggle', () => { drawHeat(); drawChart(); });
  $('#show-cache').addEventListener('change', (e) => {
    state.showCache = e.target.checked;
    drawChart();
  });
  new ResizeObserver(drawChart).observe($('#chart'));

  liveBoard.start();
  loadActivity();
  loadMonth();
  board.refresh();
  const slow = () => document.visibilityState === 'visible' && (loadActivity(), loadMonth());
  setInterval(slow, SLOW_POLL_MS);
  document.addEventListener('visibilitychange', slow);

  try {
    state.me = await currentUser();
  } catch {
    state.me = null;
  }
  mountHeader(state.me);
  const cta = $('#cta');
  if (state.me) {
    cta.href = '/me';
    cta.firstChild.textContent = 'Open your dashboard';
    board.rerender();
  }
}

init();
