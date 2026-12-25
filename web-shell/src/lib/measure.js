// The size of an outline on a scan, from its points and the scan's pixel
// spacing, on the one slice it is drawn on.

const unit = (mm) => (mm >= 10 ? ["cm", (v) => (v / 10).toFixed(1)] : mm >= 1 ? ["mm", (v) => v.toFixed(1)] : ["µm", (v) => `${Math.round(v * 1000)}`]);
export function lengthOf(mm) {
  const [name, n] = unit(mm);
  return `${n(mm)} ${name}`;
}

/// A box's sides in pixels, or null for any other outline.
function box(points) {
  if (points.length !== 4) return null;
  const xs = [...new Set(points.map((p) => p[0]))];
  const ys = [...new Set(points.map((p) => p[1]))];
  // Four corners in order: each differs from the next in one coordinate.
  const turns = points.every((p, i) => (p[0] === points[(i + 1) % 4][0]) !== (p[1] === points[(i + 1) % 4][1]));
  return xs.length === 2 && ys.length === 2 && turns ? [Math.abs(xs[0] - xs[1]), Math.abs(ys[0] - ys[1])] : null;
}

/// { kind, text } of a mark { points, closed, spacing: [row, column] in mm }:
/// - "box", its width × height. Its longest diameter would be its diagonal,
///   more than whatever it was drawn around;
/// - "diameter", the longest one of any other closed outline;
/// - "length" of a line.
export function measured({ points, closed, spacing }) {
  const [dy, dx] = spacing;
  const sides = closed && box(points);
  if (sides) {
    const [w, h] = [sides[0] * dx, sides[1] * dy];
    const [name, n] = unit(Math.max(w, h));
    return { kind: "box", text: `${n(w)} × ${n(h)} ${name}` };
  }
  let most = 0;
  for (const [i, a] of points.entries()) for (const b of points.slice(i + 1)) most = Math.max(most, Math.hypot((a[0] - b[0]) * dx, (a[1] - b[1]) * dy));
  return { kind: closed ? "diameter" : "length", text: lengthOf(most) };
}

/// The size with what it is: "longest diameter 1.2 cm", "1.0 × 1.2 cm
/// (width × height)".
export function named(mark) {
  const { kind, text } = measured(mark);
  return kind === "diameter" ? `longest diameter ${text}` : kind === "box" ? `${text} (width × height)` : text;
}
