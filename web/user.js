import { api, ApiError } from './api.js';
import { badgeIcon, collection, family } from './badges.js';
import { $ } from './dom.js';
import { agentName } from './format.js';
import { heatReadout, renderHeatmap } from './heatmap.js';
import { burst } from './kit/action.js';
import { compact, duration, exact, h, icon, plural, toggle } from './kit/kit.js';
import { editor, VISIBILITY } from './customize.js';
import { asSeen } from './look.js';
import { avatar, currentUser, mountHeader, toast } from './shell.js';

const host = $('#member');
const decode = (s) => { try { return decodeURIComponent(s); } catch { return s; } };
const handle = decode(location.pathname.replace(/^\/u\//, '').replace(/\/$/, ''));
const MONTH = new Intl.DateTimeFormat('en-US', { month: 'long', year: 'numeric', timeZone: 'UTC' });
const total = (t) => t.input + t.output + t.cache_read + t.cache_write;

/** One badge up close: every level's own icon over its progress, and what comes next. */
function badgeCard(b) {
  const steps = b.steps.map((s, i) => {
    const pip = h('i', {});
    pip.style.setProperty('--w', `${s.progress * 100}%`);
    return h('li', { class: s.won ? 'won' : null, 'data-level': i === b.max - 1 ? 4 : i + 1, title: s.goal }, h('span', { class: 'mini' }, badgeIcon(s)), pip,
      h('span', { class: 'sr' }, `${s.goal}: ${s.won ? 'earned' : 'not earned yet'}`));
  });
  return h('div', { class: 'badge-card', id: 'badge-card', 'data-family': b.family },
    h('h2', {}, b.title), h('p', { class: 'n' }, b.earned ? `Level ${b.level} of ${b.max}` : 'Not earned yet'),
    h('ol', { class: 'steps' }, steps),
    h('p', {}, b.maxed ? 'Top level reached' : `${b.earned ? 'Next: ' : ''}${b.goal}`, b.have && h('span', { class: 'n' }, b.have)));
}

let closeCard = () => {};
document.addEventListener('click', (e) => !e.target.closest('.badge-row') && closeCard());
document.addEventListener('keydown', (e) => e.key === 'Escape' && closeCard(true));

/** Badges as a row of small icons. Pinned ones lead, then the highest levels. Only you see the ones you have yet to earn. */
function badges(p) {
  const all = collection(p.badges ?? []).filter((b) => b.earned || p.mine);
  if (!all.length) return null;
  const pins = (p.pins ?? []).map(family);
  const place = (b) => (b.earned && pins.includes(b.family) ? pins.indexOf(b.family) : pins.length + 1 - b.level / b.max);
  const row = h('div', { class: 'badge-row' });
  const open = (b, button) => {
    const same = button.getAttribute('aria-expanded') === 'true';
    closeCard();
    if (same) return;
    const card = badgeCard(b);
    button.setAttribute('aria-expanded', 'true');
    row.append(card);
    closeCard = (refocus) => {
      closeCard = () => {};
      card.remove();
      button.setAttribute('aria-expanded', 'false');
      if (refocus) button.focus();
    };
  };
  row.append(h('ul', { 'aria-label': 'Badges' }, all.sort((a, b) => place(a) - place(b)).map((b) =>
    h('li', { class: b.earned ? 'earned' : 'locked', 'data-family': b.family, 'data-level': b.frame },
      h('button', { class: 'tile', type: 'button', title: b.title, 'aria-expanded': 'false', 'aria-controls': 'badge-card',
        'aria-label': `${b.title}, ${b.earned ? `level ${b.level} of ${b.max}` : 'not earned yet'}`, onclick: (e) => open(b, e.currentTarget) }, badgeIcon(b))))));
  return row;
}

function identity(p) {
  const facts = [p.rank && `#${p.rank} in the last 30 days`, p.joined_ms && `Joined ${MONTH.format(p.joined_ms)}`].filter(Boolean).join('. ');
  const web = /^https?:\/\//.test(p.link);
  return h('header', { class: 'who' },
    h('span', { class: 'avatar', 'aria-hidden': 'true' }, avatar(p.handle, p.picture)),
    h('div', { class: 'about' },
      h('h1', {}, p.handle),
      facts && h('p', { class: 'n' }, facts),
      p.bio && h('p', { class: 'bio' }, p.bio),
      h('p', { class: 'links-row' },
        web && h('a', { href: p.link, target: '_blank', rel: 'noopener nofollow ugc' }, p.link.replace(/^https?:\/\/(www\.)?/, '').replace(/\/$/, ''))),
      badges(p)));
}

const figure = (label, value, sub, title) => h('div', {}, h('dt', {}, label), h('dd', {}, h('span', { class: 'v', title }, value), sub && h('span', { class: 'sub' }, sub)));

function figures(p) {
  const n = total(p.totals);
  return h('dl', { class: 'figures', 'aria-label': 'All-time stats' },
    figure('Tokens', compact(n), `best day ${compact(p.best_day)}`, `${exact(n)} tokens`),
    figure('Streak', plural(p.streak.current, 'day'), `longest ${plural(p.streak.longest, 'day')}`),
    figure('Active days', exact(p.active_days), `${compact(p.totals.requests)} requests`),
    p.commits > 0 && figure('Commits', exact(p.commits)),
    p.coding_s > 0 && figure('Coding time', p.coding_s >= 36_000 ? `${Math.round(p.coding_s / 3600)} h` : duration(p.coding_s)));
}

const SERIES = {
  tokens: ['Tokens', (n) => `${compact(n)} tokens`],
  github: ['Commits', (n) => plural(n, 'commit')],
  wakatime: ['Coding time', duration],
};

function year(p) {
  const heat = h('div', {});
  const read = h('p', { class: 'read' });
  const have = Object.keys(SERIES).filter((k) => p.days[k]?.length);
  const draw = (key) => {
    const unit = SERIES[key][1];
    const show = (c) => (read.textContent = c ? heatReadout(c, unit) : `${unit(sum)} in the last year`);
    const sum = renderHeatmap(heat, p.days[key] ?? [], { describe: (n) => `${unit(n)} in the last year`, onHover: show });
    show(null);
  };
  const el = h('section', { 'aria-labelledby': 'year-h' },
    h('div', { class: 'bar-head' }, h('h2', { id: 'year-h' }, 'Past year'),
      have.length > 1 && toggle('Calendar', have.map((k) => [k, SERIES[k][0]]), have[0], draw)),
    h('div', { class: 'heat-scroll', tabindex: '0', role: 'region', 'aria-label': 'Activity calendar' }, heat), read);
  draw(have[0] ?? 'tokens');
  return el;
}

function ranking(id, title, rows, name) {
  if (!rows.length) return null;
  return h('section', { 'aria-labelledby': id }, h('div', { class: 'bar-head' }, h('h2', { id }, title)),
    h('ul', { class: 'models' }, rows.map((r) => {
      const bar = h('i');
      bar.style.setProperty('--w', `${(r.tokens / (rows[0].tokens || 1)) * 100}%`);
      return h('li', {}, h('span', {}, name(r)), h('span', { class: 'n', title: `${exact(r.tokens)} tokens` }, compact(r.tokens)), bar);
    })));
}

const fetchProfile = () => api(`/api/public/users/${encodeURIComponent(handle)}`);

const SECTION = {
  stats: figures,
  year,
  models: (p) => ranking('models-h', 'Top models', p.by_model, (r) => r.model ?? 'unknown model'),
  agents: (p) => ranking('agents-h', 'Agents', p.by_agent, (r) => agentName(r.agent)),
};

/** The page itself. Models and agents share a row when they are next to each other. */
function page(p) {
  const parts = [];
  for (const id of p.sections.filter((s) => SECTION[s])) {
    const el = SECTION[id](p);
    if (!el) continue;
    const small = id === 'models' || id === 'agents';
    if (small && parts.at(-1)?.className === 'two') parts.at(-1).append(el);
    else parts.push(small ? h('div', { class: 'two' }, el) : el);
  }
  return h('div', { class: 'page', 'data-accent': p.accent }, identity(p), parts);
}

/** What the owner sees: who can open the page, and the panel to change it with a live preview. */
function owned(p, open) {
  const label = h('p', { id: 'seen-by' });
  const button = h('button', { class: 'btn', type: 'button', 'aria-controls': 'customize', onclick: () => show(true) }, 'Customize');
  const bar = h('div', { class: 'owner' }, label, h('div', { class: 'owner-do' }, h('a', { class: 'btn', href: '/embed' }, 'Embed'), button));
  const body = h('div', { class: 'edit' });
  const draw = (draft, part) => {
    const next = page(asSeen(p, draft));
    const now = body.querySelector('.page');
    // Typing only touches the top of the page, so the rest keeps its state.
    if (part === 'identity') now.querySelector('.who').replaceWith(next.querySelector('.who'));
    else now.replaceWith(next);
  };
  const saved = (s) => {
    p = { ...p, ...s };
    toast('Profile saved');
    show(false);
  };
  function show(editing) {
    label.textContent = VISIBILITY[p.visibility].seen;
    button.hidden = editing;
    body.classList.toggle('open', editing);
    body.replaceChildren(...(editing ? [editor(p, { onChange: draw, onSaved: saved, onCancel: () => show(false) })] : []), page(asSeen(p, p)));
    if (editing) body.querySelector('h2').focus();
    else if (location.hash) history.replaceState(null, '', location.pathname);
    if (!editing && host.contains(bar)) button.focus();
  }
  show(open);
  // The header's Customize link points at the page you may already be on.
  addEventListener('hashchange', () => location.hash === '#customize' && !body.classList.contains('open') && show(true));
  host.replaceChildren(bar, body);
  if (open) body.querySelector('h2').focus();
}

/** On your own page: says so when a badge went up since your last visit here, with pixels once it is in view. */
function celebrate(p) {
  if (!p.badges?.length) return;
  const now = Object.fromEntries(collection(p.badges).map((b) => [b.family, b.level]));
  let last;
  try {
    last = JSON.parse(localStorage.getItem('phtt-badges'));
    localStorage.setItem('phtt-badges', JSON.stringify({ handle: p.handle, levels: now }));
  } catch {
    return; // storage is off, so there is no last visit to compare with
  }
  if (last?.handle !== p.handle) return;
  const up = collection(p.badges).filter((b) => b.level > (last.levels[b.family] ?? 0));
  if (!up.length) return;
  toast(up.length === 1 ? `${up[0].title} is now level ${up[0].level}` : `${up.length} badges leveled up`);
  const seen = new IntersectionObserver((entries) => {
    for (const e of entries) {
      if (!e.isIntersecting) continue;
      seen.unobserve(e.target);
      burst(e.target, 44);
    }
  }, { threshold: 0.6 });
  for (const b of up) {
    const tile = host.querySelector(`.badge-row [data-family="${b.family}"] .tile`);
    if (tile) seen.observe(tile);
  }
}

function message(title, text, ...actions) {
  host.replaceChildren(h('div', { class: 'gone' }, h('h1', {}, title), h('p', {}, text), h('p', { class: 'links-row' }, actions.filter(Boolean))));
}

async function load(me, pending = fetchProfile()) {
  let p;
  try {
    p = await pending;
  } catch (err) {
    const back = h('a', { class: 'btn', href: '/' }, 'See the leaderboard');
    const signIn = !me && h('a', { class: 'btn primary', href: '/auth/login' }, 'Sign in');
    if (err instanceof ApiError && err.status === 404) return message('Profile not available', me ? 'There is no member with this handle, or their profile is private.' : 'There is no member with this handle, or their profile is not open to everyone. Some are visible once you sign in.', signIn, back);
    return message('Could not load this profile', err.message, h('button', { class: 'btn primary', type: 'button', onclick: () => load(me) }, 'Try again'), back);
  }
  document.title = `${p.handle} | Token Tracker for Purdue Hackers (Unofficial)`;
  if (p.mine) {
    owned(p, location.hash === '#customize');
    celebrate(p);
  }
  else host.replaceChildren(page(p));
}

// Ask for the profile and the visitor together, so neither waits for the other.
const early = fetchProfile();
early.catch(() => {}); // load() reports it
const me = await currentUser().catch(() => null);
mountHeader(me);
await load(me, early);
