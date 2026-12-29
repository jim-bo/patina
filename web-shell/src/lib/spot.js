// Where to look to see what an outline is about.

const polygons = (f) => (f.geometry?.type === "Polygon" ? [f.geometry.coordinates] : f.geometry?.type === "MultiPolygon" ? f.geometry.coordinates : []);

function bounds(ring) {
  let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const [x, y] of ring) {
    x0 = Math.min(x0, x); x1 = Math.max(x1, x); y0 = Math.min(y0, y); y1 = Math.max(y1, y);
  }
  return [x0, y0, x1, y1];
}

/// How far (x, y) is from the nearest edge of `rings`, and whether it is
/// inside them, holes left out.
function within(rings, x, y) {
  let inside = false, near = Infinity;
  for (const r of rings) {
    for (let i = 0, j = r.length - 1; i < r.length; j = i++) {
      const [ax, ay] = r[j], [bx, by] = r[i];
      if (ay > y !== by > y && x < ((bx - ax) * (y - ay)) / (by - ay) + ax) inside = !inside;
      const dx = bx - ax, dy = by - ay, len = dx * dx + dy * dy;
      const t = len ? Math.max(0, Math.min(1, ((x - ax) * dx + (y - ay) * dy) / len)) : 0;
      near = Math.min(near, (x - ax - t * dx) ** 2 + (y - ay - t * dy) ** 2);
    }
  }
  return [inside, Math.sqrt(near)];
}

const GRID = 24;
/// The place in outline `f` farthest from its edge, in slide pixels, and how
/// far that is: the middle of a bent or holed outline can be outside it.
/// Places in the outlines `but` are passed over.
export function deepest(f, but = []) {
  const others = but.flatMap(polygons);
  let best = null;
  for (const rings of polygons(f)) {
    const [x0, y0, x1, y1] = bounds(rings[0]);
    const close = others.filter((o) => { const b = bounds(o[0]); return b[0] < x1 && b[2] > x0 && b[1] < y1 && b[3] > y0; });
    for (let i = 0; i < GRID; i++) {
      for (let j = 0; j < GRID; j++) {
        const x = x0 + ((i + 0.5) / GRID) * (x1 - x0), y = y0 + ((j + 0.5) / GRID) * (y1 - y0);
        let [inside, far] = within(rings, x, y);
        for (const o of inside ? close : []) {
          const [hit, d] = within(o, x, y);
          if (hit) inside = false;
          far = Math.min(far, d);
        }
        if (inside && far > (best?.far ?? 0)) best = { at: [x, y], far };
      }
    }
  }
  return best;
}

/// The view that shows what outline `f` is about, in a slide area of `size`
/// points with pixels of `mpp` µm. Focus is judged from close by (about 10×,
/// or the slide's own pixels where they are coarser); `whole` outlines, such
/// as a fold, are seen from end to end where that is farther off.
export function lookAt(f, { mpp, size, whole = false, but = [] }) {
  const near = Math.min(1, mpp || 1);
  if (whole) {
    const b = polygons(f).map((r) => bounds(r[0]));
    const [x0, y0, x1, y1] = [0, 1, 2, 3].map((i) => (i < 2 ? Math.min : Math.max)(...b.map((v) => v[i])));
    return { center: [(x0 + x1) / 2, (y0 + y1) / 2], zoom: Math.min(near, (0.7 * size[0]) / Math.max(1, x1 - x0), (0.7 * size[1]) / Math.max(1, y1 - y0)) };
  }
  const spot = deepest(f, but);
  return spot && { center: spot.at, zoom: near };
}
