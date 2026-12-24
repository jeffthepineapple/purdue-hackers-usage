import { $, h } from './dom.js';
import { burst } from './kit/action.js';
import { sign } from './kit/kit.js';
import { copyButton, INSTALLS } from './shell.js';

const windows = /win/i.test(navigator.userAgentData?.platform ?? navigator.platform);

/** The one command for the system this browser runs on. /install lists them all. */
function install() {
  const [os, cmd] = INSTALLS[windows ? 1 : 0];
  const code = h('code', {}, cmd);
  return [
    h('p', {}, 'Run this where you use a coding agent, then approve the device in your browser.'),
    h('div', { class: 'command' }, h('p', { class: 'command-label' }, os), h('pre', {}, code), copyButton('Copy', cmd, code, { class: 'btn small', 'aria-label': `Copy ${os} install command` })),
    h('p', { class: 'fine' }, 'This step checks itself off when the device connects. ', h('a', { href: '/install' }, 'Other systems and agent install')),
  ];
}

/** A one-field form that shows its own error and stays put while it saves. */
function ask({ id, label, button, submit, ...input }) {
  const field = h('input', { id, type: 'text', autocomplete: 'off', autocapitalize: 'off', spellcheck: 'false', 'aria-describedby': `${id}-msg`, ...input });
  const send = h('button', { class: 'btn primary', type: 'submit' }, button);
  const msg = h('p', { id: `${id}-msg`, class: 'error', role: 'alert' });
  const form = h('form', { class: 'field', novalidate: true, onsubmit: async (e) => {
    e.preventDefault();
    send.disabled = true;
    msg.textContent = (await submit(field.value.trim())) ?? '';
    send.disabled = false;
    if (msg.textContent) field.focus();
  } }, h('label', { for: id }, label), h('div', { class: 'row' }, field, send), msg);
  return { form, field };
}

/**
 * The setup checklist on the overview. Every step is finished right here, in any order.
 * `actions` do the saving and return an error message, or nothing when it worked.
 * `update` takes, for each step, what to show when it is done, '' when it is not, or null to leave the step out.
 */
export function createSetup({ join, github, coding, hide }) {
  const handle = ask({ id: 'setup-handle', label: 'Handle', button: 'Join', maxlength: 32, submit: join });
  const account = ask({ id: 'setup-github', label: 'GitHub username', button: 'Link', maxlength: 39, submit: github });
  const codingMsg = h('p', { class: 'error', role: 'alert' });
  const codingOn = h('button', { class: 'btn primary', type: 'button', onclick: async () => {
    codingOn.disabled = true;
    codingMsg.textContent = (await coding()) ?? '';
    codingOn.disabled = false;
  } }, 'Turn on');

  const step = (id, title, hint, ...body) => {
    const note = h('span', { class: 'note' }, hint);
    const state = h('span', { class: 'sr' });
    const summary = h('summary', {}, h('span', { class: 'box', 'aria-hidden': 'true' }), h('span', { class: 'what' }, h('b', {}, title), state, note), sign());
    const el = h('details', { class: 'step' }, summary, h('div', { class: 'x' }, body));
    // One open step at a time, so there is only ever one thing to do.
    el.addEventListener('toggle', () => el.open && steps.forEach((s) => s.el !== el && (s.el.open = false)));
    return { id, el, summary, note, hint, state, done: false };
  };
  const steps = [
    step('install', 'Connect a device', 'Counts the tokens your coding agents use', ...install()),
    step('board', 'Join the leaderboard', 'Optional', h('p', {}, 'Your handle, picture, totals and recent activity become public.'), handle.form),
    step('github', 'Link GitHub', 'Optional', h('p', {}, 'Adds your public commits, pull requests and reviews. Repo names and messages are never kept.'), account.form),
    step('coding', 'Track coding time', 'Optional', h('ol', {},
      h('li', {}, 'Install the WakaTime plugin in your editor.'),
      h('li', {}, 'Run ', h('code', {}, 'phtt setup'), ' on that machine. You do not need a WakaTime account.'),
      h('li', {}, 'Turn it on here. Only the time of each heartbeat is kept.')), h('p', {}, codingOn), codingMsg),
  ];

  const title = h('h2', { id: 'setup-h' }, 'Finish setting up');
  const count = h('span', { class: 'n' });
  const bar = h('span', { class: 'pips', 'aria-hidden': 'true' });
  const close = h('button', { class: 'btn', type: 'button', onclick: hide });
  const box = h('details', { class: 'setup' }, h('summary', {}, title, h('span', { class: 'progress' }, bar, count), sign()),
    h('div', { class: 'x' }, h('div', { class: 'steps' }, steps.map((s) => s.el)), h('p', { class: 'setup-end' }, close)));
  const el = h('section', { id: 'setup', 'aria-labelledby': 'setup-h', hidden: true }, box);

  let started = false;
  return {
    el,
    open() {
      box.open = true;
      $('summary', box).focus({ preventScroll: true });
      el.scrollIntoView({ block: 'nearest' });
    },
    update(done, me) {
      const shown = steps.filter((s) => done[s.id] !== null);
      const fresh = [];
      for (const s of steps) {
        s.el.hidden = !shown.includes(s);
        const now = !!done[s.id];
        if (started && now && !s.done) fresh.push(s);
        s.done = now;
        s.el.classList.toggle('done', now);
        s.note.textContent = done[s.id] || s.hint;
        s.state.textContent = now ? ', done.' : ', not done.';
      }
      // Never overwrite a name someone is typing.
      if (me.handle && !handle.field.value) handle.field.value = me.handle;
      const n = shown.filter((s) => s.done).length;
      const all = n === shown.length;
      count.textContent = `${n} of ${shown.length} done`;
      bar.replaceChildren(...shown.map((s) => h('i', { class: s.done && 'on' })));
      title.textContent = all ? 'You are all set' : 'Finish setting up';
      close.textContent = all ? 'Close' : 'Hide for now';

      const next = shown.find((s) => !s.done);
      if (!started) {
        // Someone with a device already has what they came for, so the rest waits behind one line.
        box.open = !done.install;
        if (next) next.el.open = true;
      } else if (fresh.length) {
        const inside = fresh.some((s) => s.el.contains(document.activeElement));
        for (const s of fresh) s.el.open = false;
        if (next && !shown.some((s) => s.el.open)) next.el.open = true;
        if (inside) (next?.summary ?? close).focus();
        if (all && box.open) burst(bar, 44);
      }
      started = true;
    },
  };
}
