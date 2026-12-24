import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join, normalize } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const root = dirname(fileURLToPath(import.meta.url));
const read = (file) => readFileSync(join(root, file), 'utf8');

/** Every module the entry pulls in, however deep. */
function imports(entry, seen = new Set()) {
  for (const [, spec] of read(entry).matchAll(/^(?:import|export)\s[^;]*?from '([^']+)';/gm)) {
    const dep = normalize(spec.startsWith('/') ? spec.slice(1) : join(dirname(entry), spec));
    if (!seen.has(dep)) imports(dep, seen.add(dep));
  }
  return seen;
}

// A module the page does not name is only found once its importer arrives, one round trip later.
test('each page preloads exactly the modules its script imports', () => {
  for (const page of ['index', 'me', 'install', 'user', 'embed', 'frame']) {
    const html = read(`${page}.html`);
    const entry = html.match(/<script type="module" src="\/?([^"]+)"/)[1];
    const named = [...html.matchAll(/<link rel="modulepreload" href="\/?([^"]+)"/g)].map((m) => m[1]);
    assert.deepEqual(named.sort(), [...imports(entry)].sort(), page);
  }
});
