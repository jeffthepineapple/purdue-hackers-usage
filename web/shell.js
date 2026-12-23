import { api, ApiError } from './api.js';
import { $, h } from './dom.js';

const BASE = location.origin;
const INSTALLS = [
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

export function avatar(name, picture) {
  const fallback = h('span', { class: 'avatar-initial' }, (name || '?').trim().charAt(0).toUpperCase() || '?');
  if (!picture) return fallback;
  const image = h('img', { src: picture, alt: '', referrerpolicy: 'no-referrer', loading: 'lazy',
    onerror: (event) => event.currentTarget.replaceWith(fallback) });
  return image;
}

/** Fills the shared header for the visitor and wires Sign out. */
export function mountHeader(me, { onSignOut } = {}) {
  $('#signin').hidden = !!me;
  $('#who').hidden = !me;
  if (!me) return;
  const name = me.user.name || me.user.handle || 'You';
  $('#who-name').textContent = name;
  $('#who-avatar').replaceChildren(avatar(name, me.user.picture));
  $('#who-label').textContent = name.split(' ')[0];
  const menu = $('#who');
  document.addEventListener('click', (e) => !menu.contains(e.target) && (menu.open = false));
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
    if (onSignOut) onSignOut();
    else location.assign('/');
  });
}
