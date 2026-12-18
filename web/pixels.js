const CELL = 18;
const DOT = 3;
const RADIUS = 150;
const FRAME_MS = 1000 / 30;

const canvas = document.createElement('canvas');
canvas.className = 'pixel-bg';
canvas.setAttribute('aria-hidden', 'true');
document.body.prepend(canvas);
const ctx = canvas.getContext('2d');

// Phones repaint a full-screen canvas on the main thread, which makes taps and tab switches lag.
// They get one still frame at 1x instead.
const still = matchMedia('(prefers-reduced-motion: reduce), (pointer: coarse), (max-width: 700px)');
const pointer = { x: -1e4, y: -1e4, power: 0 };
let cols = 0;
let rows = 0;
let ink = '#888';
let accent = '#fcd200';
let last = 0;
let raf = 0;

function readColours() {
  const css = getComputedStyle(document.documentElement);
  ink = css.getPropertyValue('--fg').trim() || ink;
  accent = css.getPropertyValue('--primary').trim() || accent;
}

function resize() {
  const dpr = still.matches ? 1 : Math.min(devicePixelRatio || 1, 2);
  canvas.width = Math.ceil(innerWidth * dpr);
  canvas.height = Math.ceil(innerHeight * dpr);
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  cols = Math.ceil(innerWidth / CELL);
  rows = Math.ceil(innerHeight / CELL);
  draw(performance.now());
}

function draw(now) {
  const t = now / 1000;
  ctx.clearRect(0, 0, innerWidth, innerHeight);
  const reach = RADIUS * (0.6 + 0.4 * pointer.power);
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < cols; c++) {
      const x = c * CELL + CELL / 2;
      const y = r * CELL + CELL / 2;
      const wave = 0.5 + 0.5 * Math.sin(c * 0.35 + t * 0.9) * Math.cos(r * 0.3 - t * 0.7);
      const dx = x - pointer.x;
      const dy = y - pointer.y;
      const near = Math.max(0, 1 - Math.hypot(dx, dy) / reach) * pointer.power;
      const size = DOT + near * 5;
      ctx.globalAlpha = 0.05 + wave * 0.1 + near * 0.85;
      ctx.fillStyle = near > 0.25 ? accent : ink;
      ctx.fillRect(Math.round(x - size / 2), Math.round(y - size / 2), Math.round(size), Math.round(size));
    }
  }
  ctx.globalAlpha = 1;
}

function tick(now) {
  raf = requestAnimationFrame(tick);
  if (now - last < FRAME_MS) return;
  last = now;
  pointer.power = Math.max(0, pointer.power - 0.02);
  draw(now);
}

function start() {
  if (!raf && !still.matches && document.visibilityState === 'visible') raf = requestAnimationFrame(tick);
}

function stop() {
  cancelAnimationFrame(raf);
  raf = 0;
}

addEventListener('pointermove', (e) => {
  pointer.x = e.clientX;
  pointer.y = e.clientY;
  pointer.power = 1;
});
addEventListener('pointerleave', () => (pointer.power = 0));
// Mobile browsers fire resize as the address bar slides during scroll; reallocating the canvas then is the lag.
let sized = { w: 0, h: 0 };
addEventListener('resize', () => {
  if (innerWidth === sized.w && innerHeight <= sized.h) return;
  sized = { w: innerWidth, h: innerHeight };
  resize();
});
document.addEventListener('visibilitychange', () => (document.visibilityState === 'visible' ? start() : stop()));
still.addEventListener('change', () => {
  stop();
  resize();
  start();
});
new MutationObserver(() => {
  readColours();
  draw(performance.now());
}).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => {
  readColours();
  draw(performance.now());
});

readColours();
sized = { w: innerWidth, h: innerHeight };
resize();
start();
