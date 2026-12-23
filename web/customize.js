import { api } from './api.js';
import { badgeIcon, collection, family } from './badges.js';
import { h, icon } from './kit/kit.js';
import { move, withScheme } from './look.js';

export const VISIBILITY = {
  public: { label: 'Everyone', hint: 'Anyone with the link, signed in or not.', seen: 'Everyone can see this page.' },
  members: { label: 'Signed-in members', hint: 'Anyone signed in with Purdue Hackers ID.', seen: 'Signed-in members can see this page.' },
  private: { label: 'Only me', hint: 'Your name on the leaderboard will not link here.', seen: 'Only you can see this page.' },
};
export const SECTIONS = { stats: 'Stats', badges: 'Badges', year: 'Past year', models: 'Top models', agents: 'Agents' };
const ACCENTS = ['yellow', 'orange', 'pink', 'periwinkle', 'blue', 'teal', 'lime'];
const MAX_PINS = 4;

const field = (id, label, input, help) => h('div', { class: 'field' }, h('label', { for: id }, label), input, help);
const pick = (input, ...kids) => h('label', { class: 'pick' }, input, ...kids);

/** The Customize panel. `onChange(draft, part)` runs on every change; `part` is "identity" when only the top of the page moved. */
export function editor(p, { onChange, onSaved, onCancel }) {
  const draft = { visibility: p.visibility, bio: p.bio, link: p.link, accent: p.accent, sections: [...p.sections], pins: [...p.pins] };
  // Hidden sections keep a place in the list so they can be moved before being shown.
  let order = [...p.sections, ...Object.keys(SECTIONS).filter((id) => !p.sections.includes(id))];
  const hidden = new Set(order.filter((id) => !p.sections.includes(id)));
  const change = (part) => onChange(draft, part);

  const who = Object.entries(VISIBILITY).map(([id, v]) => pick(
    h('input', { type: 'radio', name: 'visibility', value: id, checked: id === draft.visibility, onchange: () => (draft.visibility = id) }),
    h('span', {}, v.label, h('small', {}, v.hint))));

  const left = h('p', { class: 'fine', id: 'bio-left' });
  const count = () => (left.textContent = `${280 - [...draft.bio].length} characters left`);
  const bio = h('textarea', { id: 'bio', rows: 3, 'aria-describedby': 'bio-left', oninput: () => { draft.bio = bio.value; count(); change('identity'); } });
  bio.value = draft.bio;
  count();
  const link = h('input', { id: 'link', type: 'text', inputmode: 'url', autocapitalize: 'off', autocomplete: 'url', spellcheck: 'false', placeholder: 'example.com', oninput: () => { draft.link = withScheme(link.value.trim()); change('identity'); } });
  link.value = draft.link;

  const colors = ACCENTS.map((id) => h('label', { 'data-c': id, title: id }, h('input', { type: 'radio', name: 'accent', value: id, 'aria-label': id, checked: id === draft.accent, onchange: () => { draft.accent = id; change(); } })));

  const list = h('ul', { class: 'order' });
  function sync() {
    draft.sections = order.filter((id) => !hidden.has(id));
    pinSet.hidden = hidden.has('badges');
    change();
  }
  function drawOrder() {
    list.replaceChildren(...order.map((id, i) => {
      const step = (by, name, off) => h('button', { class: `icon-btn ${name}`, type: 'button', disabled: off, 'aria-label': `Move ${SECTIONS[id]} ${name}`, onclick: () => {
        order = move(order, id, by);
        drawOrder();
        const row = list.children[order.indexOf(id)];
        (row.querySelector(`.${name}:not(:disabled)`) ?? row.querySelector('button:not(:disabled)')).focus();
        sync();
      } }, icon('arrow-up-solid'));
      return h('li', {},
        pick(h('input', { type: 'checkbox', checked: !hidden.has(id), onchange: (e) => { hidden[e.target.checked ? 'delete' : 'add'](id); sync(); } }), SECTIONS[id]),
        step(-1, 'up', i === 0), step(1, 'down', i === order.length - 1));
    }));
  }

  const earned = collection(p.badges).filter((b) => b.earned);
  draft.pins = [...new Set(draft.pins.map(family))].flatMap((f) => earned.filter((b) => b.family === f).map((b) => b.id));
  const boxes = earned.map((b) => h('input', { type: 'checkbox', value: b.id, checked: draft.pins.includes(b.id), onchange: (e) => {
    draft.pins = e.target.checked ? [...draft.pins, b.id] : draft.pins.filter((id) => id !== b.id);
    cap();
    change('identity');
  } }));
  const cap = () => { for (const box of boxes) box.disabled = !box.checked && draft.pins.length >= MAX_PINS; };
  cap();
  const pinSet = h('fieldset', { hidden: hidden.has('badges') }, h('legend', {}, `Pinned badges, up to ${MAX_PINS}`),
    earned.length ? h('div', {}, earned.map((b, i) => h('div', { 'data-family': b.family }, pick(boxes[i], badgeIcon(b), b.title)))) : h('p', { class: 'fine' }, 'Badges you earn can be pinned under your bio.'));
  drawOrder();

  const error = h('p', { class: 'error', role: 'alert', hidden: true });
  const save = h('button', { class: 'btn primary', type: 'submit' }, 'Save');
  async function submit(e) {
    e.preventDefault();
    error.hidden = true;
    save.disabled = true;
    try {
      const body = { ...draft, bio: draft.bio.trim() };
      await api('/api/me/profile', { method: 'PUT', body });
      onSaved(body);
    } catch (err) {
      error.textContent = err.status === 401 ? 'You were signed out. Sign in again to save.' : err.message;
      error.hidden = false;
      save.disabled = false;
    }
  }
  return h('form', { id: 'customize', class: 'panel', novalidate: true, onsubmit: submit },
    h('h2', { tabindex: '-1' }, 'Customize'),
    h('fieldset', {}, h('legend', {}, 'Who can see this page'), who),
    field('bio', 'Bio', bio, left),
    field('link', 'Portfolio link', link),
    h('fieldset', {}, h('legend', {}, 'Color'), h('div', { class: 'swatches' }, colors)),
    h('fieldset', {}, h('legend', {}, 'Sections'), h('p', { class: 'fine' }, 'Hidden sections are not sent to anyone else.'), list),
    pinSet, error,
    h('div', { class: 'panel-end' }, save, h('button', { class: 'btn', type: 'button', onclick: onCancel }, 'Cancel')));
}
