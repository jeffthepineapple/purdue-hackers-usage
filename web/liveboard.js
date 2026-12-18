import { api } from './api.js';
import { h } from './dom.js';
import { compact, duration, exact } from './format.js';
import { replay } from './shell.js';

const POLL_MS = 10_000;
const TIME = new Intl.DateTimeFormat([], { hour: 'numeric', minute: '2-digit' });
const MODES = { live: 'Live', connecting: 'Connecting', offline: 'Offline' };

const GITHUB = {
  push: (n) => ['pushed ', `+${exact(n)} ${n === 1 ? 'commit' : 'commits'}`],
  pr_opened: () => ['opened ', 'a pull request'],
  pr_merged: () => ['merged ', 'a pull request'],
  review: () => ['reviewed ', 'a pull request'],
  issue: () => ['opened ', 'an issue'],
  comment: () => ['commented ', 'on GitHub'],
  release: () => ['published ', 'a release'],
  repo: () => ['created ', 'a repo'],
};

function eventLine(e, me) {
  const who = h('strong', { class: e.handle === me ? 'you' : null }, e.handle);
  if (e.kind === 'github') {
    const [verb, what] = (GITHUB[e.what] ?? GITHUB.push)(e.delta);
    return [who, ` ${verb}`, h('span', { class: 'amt' }, what)];
  }
  if (e.kind === 'wakatime') return [who, ' coded ', h('span', { class: 'amt' }, `+${duration(e.delta)}`)];
  return [who, ' used ', h('span', { class: 'model' }, e.model ?? 'a model'), ' ', h('span', { class: 'amt' }, `+${compact(e.tokens)} tokens`)];
}

/**
 * The live panel for the last 15 minutes of opted-in activity. `myHandle()` marks the visitor's
 * own rows. Call `start()` once the element is in the page.
 */
export function createLiveBoard({ myHandle = () => null, onData } = {}) {
  let seen = null;
  let active = new Set();
  const modeText = h('span', {}, MODES.connecting);
  const badge = h('p', { class: 'live', role: 'status', 'data-state': 'connecting' }, modeText);
  const tile = (key, label) => h('div', { class: 'stat', 'data-key': key }, h('dt', {}, label), h('dd', {}, h('span', { class: 'v' }, '—')));
  const stats = h('dl', { class: 'live-stats', 'aria-busy': 'true' },
    tile('devices', 'Collectors active'), tile('tokens', 'Tokens in window'), tile('rate', 'Tokens per minute'), tile('requests', 'Messages'));
  const users = h('ul', { class: 'live-users', 'aria-label': 'Active members' });
  const feed = h('ol', { class: 'live-feed', 'aria-label': 'Recent events' });
  const el = h(
    'section',
    { class: 'panel live-board', 'aria-labelledby': 'live-h' },
    h('div', { class: 'panel-head' },
      h('div', {}, h('h2', { id: 'live-h' }, 'Live board'),
        h('p', { class: 'fine' }, 'Last 15 minutes, opted-in members only.')),
      badge),
    stats,
    h('div', { class: 'live-cols' }, h('div', {}, h('h3', {}, 'Live now'), users), h('div', {}, h('h3', {}, 'Event feed'), feed)),
  );

  const set = (key, value) => {
    const cell = stats.querySelector(`[data-key="${key}"]`);
    const v = cell.querySelector('.v');
    const next = compact(value);
    if (seen && v.textContent !== next) replay(cell);
    v.textContent = next;
    v.title = exact(value);
  };

  function render(live) {
    const me = myHandle();
    set('devices', live.active_devices);
    set('tokens', live.tokens);
    set('rate', live.tokens_per_minute);
    set('requests', live.requests);
    stats.setAttribute('aria-busy', 'false');
    users.replaceChildren(
      ...(live.users.length
        ? live.users.slice(0, 10).map((u) =>
            h('li', { class: u.handle === me ? 'me' : null },
              h('span', { class: 'who-line' }, h('strong', {}, u.handle, u.handle === me ? ' (you)' : ''), h('small', {}, u.model ?? 'unknown model')),
              h('span', { class: 'user-num', title: `${exact(u.recent)} tokens in the window, ${exact(u.total)} all time` }, compact(u.recent)),
              h('time', { datetime: new Date(u.last_ms).toISOString() }, TIME.format(u.last_ms))))
        : [h('li', { class: 'empty' }, 'Nobody opted in has used an agent in the last 15 minutes.')]),
    );
    const keyOf = (e) => `${e.handle}|${e.kind}|${e.at_ms}|${e.model ?? ''}`;
    const items = live.feed.slice(0, 12).map((e) =>
      h('li', { class: seen && !seen.has(keyOf(e)) ? `kind-${e.kind} flash` : `kind-${e.kind}` },
        h('time', { datetime: new Date(e.at_ms).toISOString() }, TIME.format(e.at_ms)),
        h('span', { class: 'line' }, ...eventLine(e, me))));
    feed.replaceChildren(...(items.length ? items : [h('li', { class: 'empty' }, 'No events yet. Install the collector and start a session.')]));
    seen = new Set(live.feed.map(keyOf));
    active = new Set(live.users.map((u) => u.handle));
    onData?.(live);
  }

  function mode(next) {
    badge.dataset.state = next;
    modeText.textContent = MODES[next];
  }

  async function poll() {
    try {
      render(await api('/api/public/live'));
      mode('live');
    } catch {
      mode('offline');
    }
  }

  return {
    el,
    poll,
    isActive: (handle) => active.has(handle),
    start() {
      poll();
      setInterval(() => document.visibilityState === 'visible' && poll(), POLL_MS);
      document.addEventListener('visibilitychange', () => document.visibilityState === 'visible' && poll());
    },
  };
}
