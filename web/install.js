import { currentUser, fillInstalls, mountHeader } from './shell.js';
import { h } from './dom.js';

const PROMPT = `Install the Token Tracker collector (phtt) on this machine for me.

1. Detect the OS. On macOS or Linux run:
   curl --proto '=https' --tlsv1.2 -LsSf ${location.origin}/install.sh | sh -s -- --no-setup
   On Windows (PowerShell) run:
   irm ${location.origin}/install.ps1 | iex
   Read the script first if you want to check it. It is open source: https://github.com/jeffthepineapple/purdue-hackers-usage
2. If \`phtt\` is not found, use the path the installer printed or open a new shell. Run \`phtt setup --dry-run --yes\` and show me what it found.
3. Run \`phtt setup --yes --backfill 30d\`. It prints a Purdue Hackers ID sign-in link. Show me that link and wait while I approve this device in my browser. Do not try to sign in for me.
4. Run \`phtt status\` and \`phtt doctor\` and tell me whether the collector is running and which agents (Codex, Claude Code, OMP, Pi) were found.

Only token counts are collected. No prompts, replies, paths or secrets are sent, and \`phtt preview\` shows exactly what would be sent. Do not edit any other files. If a step fails, stop and tell me the error.`;

function mountAgentPrompt() {
  const code = h('code', {}, PROMPT);
  const copy = h('button', { class: 'btn primary', type: 'button', 'aria-label': 'Copy agent install prompt' }, 'Copy prompt');
  let timer;
  copy.addEventListener('click', async () => {
    clearTimeout(timer);
    try {
      await navigator.clipboard.writeText(PROMPT);
      copy.textContent = 'Copied';
    } catch {
      const range = document.createRange();
      range.selectNodeContents(code);
      getSelection().removeAllRanges();
      getSelection().addRange(range);
      copy.textContent = 'Press Ctrl+C';
    }
    timer = setTimeout(() => (copy.textContent = 'Copy prompt'), 2500);
  });

  const agent = document.querySelector('[data-agent-prompt]');
  agent.append(
    h('div', { class: 'tab-row' },
      h('p', { class: 'fine' }, 'Paste into Claude Code, Codex, OMP or Pi. It installs, then waits for you to approve the sign-in.'),
      copy),
    h('div', { class: 'command' }, h('pre', {}, code)));

  const root = document.querySelector('[data-tabs]');
  const panels = [...root.querySelectorAll('[data-tab]')];
  const tabs = panels.map((panel, i) => {
    panel.setAttribute('role', 'tabpanel');
    panel.id = `tab-${i}`;
    panel.setAttribute('aria-labelledby', `tabbtn-${i}`);
    return h('button', { class: 'tab', type: 'button', role: 'tab', id: `tabbtn-${i}`, 'aria-controls': `tab-${i}` }, panel.dataset.tab);
  });
  const select = (i, focus) => {
    tabs.forEach((t, n) => {
      t.setAttribute('aria-selected', String(n === i));
      t.tabIndex = n === i ? 0 : -1;
      panels[n].hidden = n !== i;
    });
    if (focus) tabs[i].focus();
  };
  tabs.forEach((t, i) => {
    t.addEventListener('click', () => select(i));
    t.addEventListener('keydown', (e) => {
      if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
        e.preventDefault();
        select((i + 1) % tabs.length, true);
      }
    });
  });
  document.querySelector('[data-tablist]').append(h('div', { class: 'tablist', role: 'tablist', 'aria-label': 'Install method' }, tabs));
  select(0);
}

fillInstalls();
mountAgentPrompt();
currentUser()
  .catch(() => null)
  .then((me) => mountHeader(me));
