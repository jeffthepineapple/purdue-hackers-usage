import { DEFAULTS, embedPath, embedWidth, isHandle, OPTIONS, SHOWS, snippet } from './embeds.js';
import { $, h } from './dom.js';
import { toggle } from './kit/kit.js';
import { copyButton, currentUser, mountHeader, profileUrl } from './shell.js';

const form = $('#options');
const preview = $('#preview');
const hint = $('#hint');
const code = $('#code');
const o = { ...DEFAULTS };
let me = null;
let height = 0;
let watch;

const isBoard = () => o.show === 'leaderboard';
const group = (legend, ...kids) => h('fieldset', {}, h('legend', {}, legend), ...kids);
const radio = (key, value, change) => h('input', { type: 'radio', name: key, value, checked: o[key] === value, onchange: () => { o[key] = value; change(); } });
const segments = (key, legend) => group(legend, toggle(legend, Object.entries(OPTIONS[key]), o[key], (value) => { o[key] = value; reload(); }));

function say(...words) {
  hint.replaceChildren(...words);
  hint.hidden = !words.length;
}

function drawCode() {
  const text = snippet(o, location.origin, height);
  const source = h('code', {}, text);
  code.replaceChildren(h('div', { class: 'command' }, h('p', { class: 'command-label' }, 'HTML'), h('pre', {}, source),
    copyButton('Copy HTML', text, source, { class: 'btn primary' })),
  h('p', { class: 'fine' }, 'Paste it anywhere your site takes HTML. It shows only what everyone can see here, and stops showing a profile once it is no longer public.'));
}

/** Runs whenever the framed page changes size, which includes when its data arrives. */
function measure() {
  const doc = preview.contentDocument;
  const { state } = doc.documentElement.dataset;
  if (!state || preview.hidden) return;
  height = Math.ceil(doc.body.getBoundingClientRect().height);
  preview.style.height = `${height}px`;
  code.hidden = state !== 'ok';
  if (state === 'ok') {
    say();
    drawCode();
  } else if (state === 'error') say('The preview could not load. Change an option to try again.');
  else if (me?.handle === o.handle) say('Only public profiles can be embedded. ', h('a', { href: `${profileUrl(o.handle)}#customize` }, 'Let everyone see yours'), ' first.');
  else say('Only public profiles can be embedded. Check the handle, or ask its owner to make the profile public.');
}

preview.addEventListener('load', () => {
  watch?.disconnect();
  const doc = preview.contentDocument;
  if (!doc?.getElementById('frame')) return;
  watch = new ResizeObserver(measure);
  watch.observe(doc.body);
});

/** Loads the preview again, for options that change what it shows. */
function reload() {
  code.hidden = true;
  if (!isBoard() && !isHandle(o.handle)) {
    preview.hidden = true;
    return say(o.handle ? 'A handle is 2 to 32 lowercase letters, numbers, dashes or underscores.' : 'Enter a handle to see the preview.');
  }
  say();
  preview.hidden = false;
  preview.style.maxWidth = `${embedWidth(o)}px`;
  // Replacing keeps every try out of the back button's way.
  preview.contentWindow.location.replace(embedPath(o));
}

/** Frame, color and background change in place, without a flash. */
function restyle() {
  const doc = preview.contentDocument;
  const frame = doc?.getElementById('frame');
  if (!doc?.documentElement.dataset.state || !frame) return reload();
  doc.documentElement.dataset.theme = o.theme;
  frame.dataset.frame = o.frame;
  frame.dataset.accent = o.color;
  measure();
}

let typing;
const handle = h('input', { id: 'handle', type: 'text', autocapitalize: 'off', autocomplete: 'off', spellcheck: 'false', maxlength: 32, oninput: () => {
  o.handle = handle.value.trim().toLowerCase().replace(/^@/, '');
  clearTimeout(typing);
  typing = setTimeout(reload, 350);
} });

const about = h('div', { class: 'panel-part' });
function drawAbout() {
  about.replaceChildren(...(isBoard()
    ? [segments('by', 'Rank by'), segments('range', 'Time'), segments('rows', 'Rows')]
    : [h('div', { class: 'field' }, h('label', { for: 'handle' }, 'Handle'), handle), o.show === 'calendar' && segments('data', 'Days show')].filter(Boolean)));
}

function mount() {
  handle.value = o.handle;
  const theme = toggle('Background', Object.entries(OPTIONS.theme), o.theme, (value) => { o.theme = value; restyle(); });
  form.addEventListener('submit', (e) => e.preventDefault());
  form.replaceChildren(
    group('Show', h('div', { class: 'choices' }, Object.entries(SHOWS).map(([id, label]) =>
      h('label', { class: 'pick' }, radio('show', id, () => { drawAbout(); reload(); }), label)))),
    about,
    group('Frame', h('div', { class: 'samples' }, Object.entries(OPTIONS.frame).map(([id, label]) =>
      h('label', {}, radio('frame', id, restyle), h('span', { class: 'framed', 'data-frame': id, 'aria-hidden': 'true' }, h('span', { class: 'inside' })), label)))),
    group('Color', h('div', { class: 'swatches' }, Object.entries(OPTIONS.color).map(([id, label]) => {
      const input = radio('color', id, restyle);
      input.setAttribute('aria-label', label);
      return h('label', { 'data-c': id, title: label }, input);
    }))),
    group('Background', theme));
  drawAbout();
  reload();
}

/** The option list comes from the same table the embeds read, so it cannot go stale. */
const WHAT = { by: 'Leaderboard: rank by', range: 'Leaderboard: time', rows: 'Leaderboard: rows', data: 'Calendar: what days show', frame: 'Frame', color: 'Color', theme: 'Background' };
function drawDocs() {
  $('#refs').replaceChildren(...Object.entries(WHAT).map(([key, what]) => h('div', {}, h('dt', {}, h('code', {}, key)),
    h('dd', {}, what, h('span', { class: 'values' }, Object.keys(OPTIONS[key]).map((v) => h('code', { class: v === DEFAULTS[key] ? 'is-default' : null }, v === DEFAULTS[key] ? `${v} (default)` : v)))))));
  $('[data-origin]').textContent = location.origin;
  $('#react').textContent = `<iframe
  src="${location.origin}/embed/leaderboard"
  title="Token Tracker leaderboard"
  width={480}
  height={376}
  loading="lazy"
  style={{ border: 0, maxWidth: '100%', colorScheme: 'light' }}
/>`;
}

drawDocs();
const session = await currentUser().catch(() => null);
mountHeader(session);
me = session?.user ?? null;
// Your own card is the likely reason to be here. `?show=` lets other pages ask for something else.
const asked = new URLSearchParams(location.search).get('show');
if (me?.handle) Object.assign(o, { handle: me.handle, show: 'card' });
if (Object.hasOwn(SHOWS, asked ?? '')) o.show = asked;
mount();
