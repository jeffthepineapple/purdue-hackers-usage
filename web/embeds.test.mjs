import assert from 'node:assert/strict';
import test from 'node:test';
import { DEFAULTS, embedPath, readEmbed, snippet } from './embeds.js';

const read = (path) => { const url = new URL(path, 'https://x'); return readEmbed(url.pathname, url.search); };

test('an address reads back as the options that made it', () => {
  for (const o of [
    DEFAULTS,
    { ...DEFAULTS, by: 'commits', range: 'all', rows: '10', frame: 'window', color: 'teal', theme: 'light' },
    { ...DEFAULTS, show: 'card', handle: 'ada' },
    { ...DEFAULTS, show: 'badges', handle: 'ada_l', frame: 'none' },
    { ...DEFAULTS, show: 'calendar', handle: 'a-b', data: 'commits', color: 'pink' },
  ]) assert.deepEqual(read(embedPath(o)), o);
  assert.equal(embedPath({ ...DEFAULTS, show: 'card', handle: 'ada' }), '/embed/u/ada');
});

test('unknown values fall back and unknown addresses name nothing', () => {
  assert.deepEqual(read('/embed/leaderboard?rows=9999&frame=constructor&color=%22'), DEFAULTS);
  for (const path of ['/embed/', '/embed/u/', '/embed/u/%3Cscript%3E', '/embed/u/a/b']) assert.equal(read(path), null);
});

test('the snippet is one iframe with its ampersands escaped', () => {
  const html = snippet({ ...DEFAULTS, show: 'badges', handle: 'ada', frame: 'pixel' }, 'https://tokens.phack.sh', 300);
  assert.match(html, /^<iframe src="https:\/\/tokens\.phack\.sh\/embed\/u\/ada\?show=badges&amp;frame=pixel" title="ada on Token Tracker" width="460" height="300" [^<>]*><\/iframe>$/);
});
