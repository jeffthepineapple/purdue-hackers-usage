import { codeOf, compact, h, icon, keyed, METRICS, put, relTime, say, upper } from './kit/kit.js';
import { lane, laneScale } from './kit/lane.js';

/** The overview's live half: your rank in a sentence, the last 15 minutes, and what you did last. */
export function createProfile() {
  const rank = h('p', { class: 'rank' });
  const gap = h('p', { class: 'gap' });
  const now = h('p', { class: 'n now-line' });
  const track = lane();
  const live = h('div', { class: 'hero' }, h('div', { class: 'hero-top' }, rank, h('div', {}, gap, now)),
    track, h('p', { class: 'ends n', 'aria-hidden': 'true' }, h('span', {}, '15 min ago'), h('span', {}, 'now')));
  const joinText = h('p', {});
  const joinLink = h('a', { class: 'btn primary', href: '#settings' }, 'Join the leaderboard');
  const join = h('div', { class: 'join' }, joinText, joinLink);
  const list = h('ul', { class: 'mine' });
  const recent = h('section', { class: 'panel', 'aria-labelledby': 'mine-h' }, h('div', { class: 'panel-head' }, h('h2', { id: 'mine-h' }, 'Recent')), list);

  const event = (e) => {
    if (e.key === 'none') return h('li', { class: 'none' }, 'Nothing in the last 15 minutes.');
    const text = h('span', {});
    const ago = h('span', { class: 'n' });
    const li = h('li', {}, icon(e.kind === 'github' ? codeOf(e).icon : e.kind === 'wakatime' ? 'clock' : 'bolt'), text, ago);
    li.update = (x) => {
      text.textContent = upper(say(x));
      ago.textContent = relTime(x.at_ms);
    };
    return li;
  };

  return {
    el: h('div', { id: 'you' }, join, live),
    recent,
    update(s, me, user) {
      live.hidden = recent.hidden = !me;
      join.hidden = !!me || !s.loaded;
      joinLink.hidden = !!user.public;
      joinText.textContent = user.public ? 'No usage in the last 30 days. Your rank appears with your first tokens.' : 'Your rank and live activity show here once you join the leaderboard.';
      if (!me) return;
      const show = METRICS[me.by].show;
      const behind = s.rows[me.rank];
      put(rank, `#${me.rank}`);
      gap.textContent = [
        me.ahead ? `${show(me.gap)} behind ${me.ahead.handle}` : `First of ${s.rows.length}`,
        behind && `${show(me.value - behind.value)} ahead of ${behind.handle}`,
      ].filter(Boolean).join(', ');
      now.textContent = me.live ? `${me.live.model ?? 'Unknown model'}, ${relTime(me.live.last_ms)}, ${compact(me.live.recent)} tokens in 15 min` : 'Idle for the last 15 minutes';
      track.update(me, laneScale({ ...s, log: me.events }));
      keyed(list, me.events.length ? me.events.slice(0, 5) : [{ key: 'none' }], (e) => e.key, event);
    },
  };
}
