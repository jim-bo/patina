// Where a still picture of a slide goes while the viewer is on its way: just
// where the viewer will draw the slide, so that one gives way to the other
// without a jump. The sums are those of crates/patina-types/src/viewport.rs.

/// How much of the free part of the window a whole slide takes.
const FIT = 0.95;

/// The view the viewer starts with, [x, y, zoom] with x, y in the middle of
/// the window (level-0 pixels) and zoom in CSS pixels per slide pixel: the
/// link's, else the whole slide in the part `pad` leaves free.
export function startView([w, h], stage, pad, view = null) {
  if (view) return view;
  const free = { w: Math.max(1, stage.w - pad.left - pad.right), h: Math.max(1, stage.h - pad.top - pad.bottom) };
  const zoom = Math.min(free.w / w, free.h / h) * FIT;
  return [w / 2 - (pad.left - pad.right) / 2 / zoom, h / 2 - (pad.top - pad.bottom) / 2 / zoom, zoom];
}

/// The slide's place in the window, in CSS pixels.
export function placeOf([w, h], stage, [x, y, zoom]) {
  return { left: stage.w / 2 - x * zoom, top: stage.h / 2 - y * zoom, width: w * zoom, height: h * zoom };
}

/// The most tiles a still is made of: they share the line with the viewer.
const MOST = 24;

/// The tiles that fill the window at `view`, each with its place, from the
/// coarsest level that is sharp enough, or a coarser one where that takes
/// more than MOST. `info` is the slide's, as the server gives it.
export function tilesAt(info, stage, view) {
  const place = placeOf([info.levels[0].width, info.levels[0].height], stage, view);
  let level = info.levels.findLastIndex((l) => l.downsample <= 1 / view[2] + 1e-6);
  for (level = Math.max(0, level); level < info.levels.length; level++) {
    const { width, height } = info.levels[level];
    const [kx, ky] = [place.width / width, place.height / height];
    const ts = info.tile_size;
    const span = (from, size, k, n) => [Math.max(0, Math.floor(-from / k / ts)), Math.min(Math.ceil(n / ts), Math.ceil((size - from) / k / ts))];
    const [c0, c1] = span(place.left, stage.w, kx, width);
    const [r0, r1] = span(place.top, stage.h, ky, height);
    if (c1 <= c0 || r1 <= r0) return [];
    if ((c1 - c0) * (r1 - r0) > MOST && level < info.levels.length - 1) continue;
    const tiles = [];
    for (let r = r0; r < r1; r++) {
      for (let c = c0; c < c1; c++) {
        const [x, y] = [c * ts, r * ts];
        tiles.push({ level, col: c, row: r, left: place.left + x * kx, top: place.top + y * ky, width: Math.min(ts, width - x) * kx, height: Math.min(ts, height - y) * ky });
      }
    }
    return tiles;
  }
  return [];
}
