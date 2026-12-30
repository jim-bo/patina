// A finger that lands on a slider while scrolling: the browser moves the
// slider before it knows which way the finger goes. What the slider says is
// held back until the finger has gone sideways, and never passed on when it
// goes up or down. A tap still sets it.
const FAR = 8;
/// The slider under the finger: { slider, x, y, was, asked: the value held back,
/// way: null | "along" | "past" }
let held = null;

const isSlider = (e) => e instanceof HTMLInputElement && e.type === "range";

function down(e) {
  held = null;
  if (e.pointerType === "touch" && e.isPrimary && isSlider(e.target)) held = { slider: e.target, x: e.clientX, y: e.clientY, was: e.target.value, way: null };
}
function move(e) {
  if (!held || held.way || !e.isPrimary) return;
  const [dx, dy] = [Math.abs(e.clientX - held.x), Math.abs(e.clientY - held.y)];
  if (Math.max(dx, dy) >= FAR) held.way = dx > dy ? "along" : "past";
}
function said(e) {
  if (!held || e.target !== held.slider || held.way === "along") return;
  e.stopImmediatePropagation();
  if (!held.way && held.slider.value !== held.was) held.asked = held.slider.value;
  held.slider.value = held.was;
}
/// The browser took the finger for scrolling.
const cancel = () => held && !held.way && (held.way = "past");
/// A tap: what it asked for counts now.
function up() {
  if (!held || held.way) return;
  const { slider, asked } = held;
  held = null;
  if (asked === undefined) return;
  slider.value = asked;
  for (const type of ["input", "change"]) slider.dispatchEvent(new Event(type, { bubbles: true }));
}
/// The browser's own last `change` comes before the next task.
function end() {
  const h = held;
  if (h) setTimeout(() => held === h && (held = null));
}

for (const [type, f] of [["pointerdown", down], ["pointermove", move], ["input", said], ["change", said], ["pointercancel", cancel], ["pointerup", up], ["touchend", end], ["touchcancel", end]]) addEventListener(type, f, { capture: true, passive: true });
