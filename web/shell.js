import { api, ApiError } from './api.js';
import { $, h } from './dom.js';

const BASE = location.origin;
export const INSTALLS = [
  ['macOS and Linux', `curl --proto '=https' --tlsv1.2 -LsSf ${BASE}/install.sh | sh`],
  ['Windows (PowerShell)', `irm ${BASE}/install.ps1 | iex`],
];

let toastTimer;
export function toast(message) {
  const el = $('#toast');
  el.textContent = message;
  el.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove('show'), 4000);
}

export function setText(el, text) {
  el.textContent = text ?? '';
  el.hidden = !text;
}

export function replay(el, cls = 'flash') {
  el.classList.remove(cls);
  void el.offsetWidth;
  el.classList.add(cls);
}

export function pressGroup(group, value) {
  for (const b of group.querySelectorAll('button')) b.setAttribute('aria-pressed', String(b.dataset.range === value));
}

/** Copies `text` and answers in its own label. Without clipboard access it selects `source` instead. */
export function copyButton(label, text, source, attrs) {
  const say = (words, done) => {
    // A new element each time, so the words arrive with the entry transition in site.css.
    button.replaceChildren(h('span', { class: 'word' }, words));
    button.classList.toggle('done', done);
  };
  let timer;
  const button = h('button', { type: 'button', ...attrs, onclick: async () => {
    clearTimeout(timer);
    try {
      await navigator.clipboard.writeText(text);
      say('Copied', true);
    } catch {
      getSelection().selectAllChildren(source);
      say('Press Ctrl+C', false);
    }
    timer = setTimeout(() => say(label, false), 2500);
  } }, label);
  return button;
}

function installBlock() {
  return h(
    'div',
    { class: 'install' },
    INSTALLS.map(([os, cmd]) => {
      const code = h('code', {}, cmd);
      const copy = copyButton('Copy', cmd, code, { class: 'btn small', 'aria-label': `Copy ${os} install command` });
      return h('div', { class: 'command' }, h('p', { class: 'command-label' }, os), h('pre', {}, code), copy);
    }),
  );
}

export function fillInstalls() {
  for (const slot of document.querySelectorAll('[data-install]')) slot.replaceChildren(installBlock());
}

export function confirmDialog({ title, body, confirmLabel, phrase }) {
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
  return new Promise((resolve) => dlg.addEventListener('close', () => resolve(dlg.returnValue === 'ok'), { once: true }));
}

/** The signed-in user, or null when signed out. Other failures propagate. */
export async function currentUser() {
  try {
    return await api('/api/me');
  } catch (err) {
    if (err instanceof ApiError && err.status === 401) return null;
    throw err;
  }
}

/** A member's profile page. */
export const profileUrl = (handle) => `/u/${encodeURIComponent(handle)}`;

export function avatar(name, picture) {
  const fallback = h('span', { class: 'avatar-initial' }, (name || '?').trim().charAt(0).toUpperCase() || '?');
  if (!picture) return fallback;
  const image = h('img', { src: picture, alt: '', referrerpolicy: 'no-referrer', loading: 'lazy',
    onerror: (event) => event.currentTarget.replaceWith(fallback) });
  return image;
}

let viewer = null;
/** Points a member's name at their profile when this visitor may open it, else leaves it as plain text. */
export function linkProfile(a, { handle, profile } = {}) {
  if (profile === 'public' || (viewer && (profile === 'members' || (handle && viewer.handle === handle)))) a.href = profileUrl(handle);
  else a.removeAttribute('href');
}

const SEEN = 'phtt-me';

/** Your own pages: Dashboard and Profile in the bar, and shortcuts in the account menu. */
function myLinks(user) {
  for (const a of document.querySelectorAll('[data-mine]')) a.remove();
  if (!user) return;
  const here = location.pathname;
  const own = user.handle ? profileUrl(user.handle) : null;
  const link = (href, label, attrs) => h('a', { href, 'data-mine': true, ...attrs }, label);
  const top = (href, label) => link(href, label, { class: 'to', 'aria-current': here === href && 'page' });
  $('.links a[href="/"]').after(...[top('/me', 'Dashboard'), own && top(own, 'Profile')].filter(Boolean));
  $('#logout').before(...(own
    ? [link(`${own}#customize`, 'Customize profile')]
    : [link('/me#settings', 'Set up your profile')]),
  link('/embed', 'Embed on your site'), link('/me#devices', 'Devices'), link('/me#settings', 'Settings'));
}

/** Shows who is signed in, and keeps it for the next page load so the header does not jump. */
export function showUser(user) {
  try {
    if (!user) for (const key of [SEEN, 'phtt-badges']) localStorage.removeItem(key);
    else localStorage.setItem(SEEN, JSON.stringify({ name: user.name, handle: user.handle, picture: user.picture }));
  } catch {
    /* storage is off: the header just waits for the server */
  }
  $('#signin').hidden = !!user;
  $('#who').hidden = !user;
  myLinks(user);
  if (!user) return;
  const name = user.name || user.handle || 'You';
  $('#who-name').textContent = name;
  $('#who-avatar').replaceChildren(avatar(name, user.picture));
  $('#who-label').textContent = name.split(' ')[0];
}

// Paint the last visitor straight away. /api/me corrects it a moment later.
try {
  const last = JSON.parse(localStorage.getItem(SEEN));
  if (last) showUser(last);
} catch {
  /* nothing usable stored */
}

/** Fills the shared header for the visitor and wires Sign out. */
export function mountHeader(me, { onSignOut } = {}) {
  viewer = me?.user ?? null;
  showUser(viewer);
  if (!me) return;
  const menu = $('#who');
  document.addEventListener('click', (e) => !menu.contains(e.target) && (menu.open = false));
  // A shortcut to the page you are on does not reload it, so close the menu ourselves.
  menu.addEventListener('click', (e) => e.target.closest('a') && (menu.open = false));
  menu.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape' || !menu.open) return;
    menu.open = false;
    menu.querySelector('summary').focus();
  });
  $('#logout').addEventListener('click', async () => {
    try {
      await api('/auth/logout', { method: 'POST' });
    } catch (err) {
      if (!(err instanceof ApiError) || err.status !== 401) return toast(`Sign out failed: ${err.message}`);
    }
    showUser(null);
    if (onSignOut) onSignOut();
    else location.assign('/');
  });
}
