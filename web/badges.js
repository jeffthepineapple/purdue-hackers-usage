import { ART, artPath } from './badge-art.js';
import { compact, duration, exact } from './format.js';

const days = (n) => `${exact(n)} ${n === 1 ? 'day' : 'days'}`;

/** How each badge family phtt-server awards is named and measured. */
export const BADGES = {
  tokens: { name: 'Token Maxxer', goal: (n) => `Use ${compact(n)} tokens`, show: compact },
  best_day: { name: 'Wallet Obliterator', goal: (n) => `Use ${compact(n)} tokens in one day`, show: compact },
  streak: { name: 'HR Is Concerned', goal: (n) => `Use an agent ${days(n)} in a row`, show: exact },
  days: { name: 'Grass Dodger', goal: (n) => `Be active on ${days(n)}`, show: exact },
  models: { name: 'Commitment Issues', goal: (n) => `Use ${n} different models`, show: exact },
  agents: { name: 'Meat Proxy', goal: (n) => `Use ${n} different agents`, show: exact },
  commits: { name: 'git push -\u2060-\u2060prayer', goal: (n) => `Make ${exact(n)} commits`, show: exact },
  coding: { name: 'Posture Destroyer', goal: (n) => `Code for ${duration(n)}`, show: duration },
};

/** A badge's own pixel art as an icon. */
export function badgeIcon({ path }) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  for (const [k, v] of Object.entries({ viewBox: '0 0 12 12', fill: 'currentColor', class: 'icon', 'aria-hidden': 'true', 'shape-rendering': 'crispEdges' })) svg.setAttribute(k, v);
  const shape = document.createElementNS(ns, 'path');
  shape.setAttribute('d', path);
  svg.append(shape);
  return svg;
}

/**
 * One upgradable badge per family, in family order, as it looks at the level reached. `goal`, `progress` and
 * `have` are about the next level. Its id is what gets pinned. Unknown families are skipped.
 */
export function collection(badges) {
  return badges.flatMap((b) => {
    const kind = BADGES[b.id];
    if (!kind) return [];
    const max = b.tiers.length;
    const level = Math.min(b.level, max);
    // The top level of a short family gets the same double frame as the others.
    const frame = level === max ? 4 : level;
    const tier = b.tiers[Math.min(level, max - 1)];
    // Each level has its own badge: its art, and whether it has been won.
    const steps = b.tiers.map((t, i) => ({ path: artPath(ART[b.id]?.[i] ?? ''), goal: kind.goal(t), won: i < level, progress: i < level ? 1 : i === level && b.value != null ? Math.min(1, b.value / t) : 0 }));
    return [{
      steps,
      id: `${b.id}-${Math.max(level, 1)}`, family: b.id, level, max, frame, earned: level > 0, maxed: level === max,
      title: kind.name, goal: kind.goal(tier), path: artPath(ART[b.id]?.[Math.max(level, 1) - 1] ?? ''),
      progress: Math.min(1, b.value / tier),
      // No value means the member hides their stats.
      have: b.value == null ? '' : level === max ? kind.show(b.value) : `${kind.show(b.value)} of ${kind.show(tier)}`,
    }];
  });
}

/** Pins are stored per level, so match them by family: a pinned badge follows its upgrades. */
export const family = (id) => id.slice(0, id.lastIndexOf('-'));
