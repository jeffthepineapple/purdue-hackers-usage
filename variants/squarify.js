/** Squarified treemap. `items` need `area` (any unit), largest first. Returns `{item, x, y, w, h}` filling the box. */
export function squarify(items, width, height) {
  const total = items.reduce((s, i) => s + i.area, 0);
  const scale = total ? (width * height) / total : 0;
  const out = [];
  let box = { x: 0, y: 0, w: width, h: height };
  let row = [];
  const worst = (r, side) => {
    const sum = r.reduce((s, i) => s + i.a, 0);
    return Math.max((side * side * Math.max(...r.map((i) => i.a))) / (sum * sum), (sum * sum) / (side * side * Math.min(...r.map((i) => i.a))));
  };
  const flush = () => {
    const sum = row.reduce((s, i) => s + i.a, 0);
    const across = box.w < box.h; // lay the row along the shorter side
    const thick = sum / (across ? box.w : box.h);
    let at = 0;
    for (const { item, a } of row) {
      const len = a / thick;
      out.push(across ? { item, x: box.x + at, y: box.y, w: len, h: thick } : { item, x: box.x, y: box.y + at, w: thick, h: len });
      at += len;
    }
    box = across ? { ...box, y: box.y + thick, h: box.h - thick } : { ...box, x: box.x + thick, w: box.w - thick };
    row = [];
  };
  for (const item of items) {
    const next = { item, a: item.area * scale };
    const side = Math.min(box.w, box.h);
    if (row.length && worst([...row, next], side) > worst(row, side)) flush();
    row.push(next);
  }
  if (row.length) flush();
  return out;
}
