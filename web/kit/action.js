// The excitement on the leaderboard. Everything here is decoration over data the page already shows:
// it is hidden from assistive tech, cleans up after itself, and does nothing under reduced motion.
import { h, reduced } from './kit.js';

const OUT = 'cubic-bezier(0.2, 0, 0, 1)';
const calm = () => reduced.matches || document.visibilityState !== 'visible';
const onScreen = (r) => r.bottom > 0 && r.top < innerHeight;

/** Runs one throwaway element through `frames`, then removes it. */
function once(parent, el, frames, options) {
  parent.append(el);
  el.animate(frames, { easing: OUT, fill: 'both', ...options }).finished.then(() => el.remove(), () => el.remove());
}

/** "+34.2K" lifts off `target`. */
export function pop(target, text) {
  if (calm() || !onScreen(target.getBoundingClientRect())) return;
  once(target, h('span', { class: 'pop n', 'aria-hidden': 'true' }, text), [
    { transform: 'translateY(8px) scale(0.9)', opacity: 0 },
    { transform: 'translateY(-10px) scale(1.08)', opacity: 1, offset: 0.18 },
    { transform: 'translateY(-16px) scale(1)', opacity: 1, offset: 0.65 },
    { transform: 'translateY(-40px) scale(1)', opacity: 0 },
  ], { duration: 1400 });
}

/** A band of dither crosses the row. */
export function sweep(row) {
  if (calm() || !onScreen(row.getBoundingClientRect())) return;
  once(row, h('span', { class: 'sweep', 'aria-hidden': 'true' }), [{ clipPath: 'inset(0 100% 0 0)' }, { clipPath: 'inset(0 35% 0 35%)' }, { clipPath: 'inset(0 0 0 100%)' }], { duration: 700, easing: 'steps(9)' });
}

/** Square pixels fly out of `target`. */
export function burst(target, count) {
  const r = target.getBoundingClientRect();
  if (calm() || !onScreen(r)) return;
  const box = h('div', { class: 'burst', 'aria-hidden': 'true' });
  box.style.left = `${r.left + Math.min(r.width / 2, 90)}px`;
  box.style.top = `${r.top + r.height / 2}px`;
  document.body.append(box);
  const flights = Array.from({ length: count }, (_, i) => {
    const bit = h('i', { class: i % 3 ? null : 'w' });
    const angle = (i / count) * 2 * Math.PI + Math.random() * 0.5;
    const reach = 60 + Math.random() * (60 + count * 2.5);
    const size = 5 + Math.floor(Math.random() * 3) * 4;
    bit.style.width = bit.style.height = `${size}px`;
    box.append(bit);
    const [x, y] = [Math.cos(angle) * reach * 1.4, Math.sin(angle) * reach];
    return bit.animate([
      { transform: 'translate(0, 0)', opacity: 1 },
      { transform: `translate(${x}px, ${y}px)`, opacity: 1, offset: 0.6 },
      { transform: `translate(${x * 1.1}px, ${y + 50}px)`, opacity: 0 },
    ], { duration: 700 + Math.random() * 500, easing: OUT, fill: 'both' }).finished;
  });
  Promise.allSettled(flights).then(() => box.remove());
}

/** Rolls a number toward each new value, taking until roughly the next poll, so it never sits still. */
export function counter(el, format, catchUpMs = 9000) {
  let shown = null;
  let raf = 0;
  const paint = (n) => {
    shown = n;
    el.textContent = format(Math.round(n));
  };
  return {
    /** `jump` snaps, for when the number starts meaning something else. */
    set(target, jump = false) {
      cancelAnimationFrame(raf);
      if (shown === null || jump || calm() || target < shown) return paint(target);
      const from = shown;
      const start = performance.now();
      const step = (now) => {
        const t = Math.min(1, (now - start) / catchUpMs);
        paint(from + (target - from) * t);
        if (t < 1) raf = requestAnimationFrame(step);
      };
      raf = requestAnimationFrame(step);
    },
  };
}
