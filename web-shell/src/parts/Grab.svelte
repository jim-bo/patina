<script>
  // The bar at the top of a phone's tray. Dragging it makes the tray taller or
  // shorter, a swipe down or a drag to the bottom closes it, and so does a
  // tap. The height it is left at holds for every task (`ui.tray`).
  import { ui } from "../lib/shell.svelte.js";
  let { close } = $props();

  /// Under this height, with the tasks' bar, there is nothing left to read.
  const LEAST = 170;
  /// Points a millisecond: faster than this at the end is a swipe.
  const SWIPE = 0.3;
  const STEP = 60;
  let bar;
  let held = null; // { y, tall, was, at: its moves as [ms, y] }
  let dragged = false;

  const tray = () => bar.closest(".sheet");
  /// The most it can have: `--most` in viewer.css.
  function most() {
    const all = tray().offsetParent.clientHeight;
    return bar.closest(".touring") ? all - 346 : all * 0.8 - 60;
  }

  function down(e) {
    if (!e.isPrimary || e.button) return;
    bar.setPointerCapture(e.pointerId);
    dragged = false;
    held = { y: e.clientY, tall: tray().offsetHeight, was: ui.tray.tall, at: [[e.timeStamp, e.clientY]] };
  }
  function move(e) {
    if (!held) return;
    held.at.push([e.timeStamp, e.clientY]);
    if (!dragged && Math.abs(e.clientY - held.y) < 6) return;
    dragged = true;
    ui.tray.tall = Math.max(LEAST - 60, Math.min(most(), held.tall + held.y - e.clientY));
  }
  function up(e) {
    if (!held) return;
    const { y, tall, was, at } = held;
    held = null;
    if (!dragged) return;
    // A press that comes with the end of a drag isn't a tap.
    setTimeout(() => (dragged = false));
    // Over the last moment only: one that is held still at the end is no swipe.
    const [t0, y0] = at.findLast(([t]) => e.timeStamp - t > 100) ?? at[0];
    const speed = (e.clientY - y0) / Math.max(1, e.timeStamp - t0);
    if (e.type === "pointerup" && e.clientY - y > 24 && (speed > SWIPE || tall + y - e.clientY < LEAST)) {
      // It opens again as tall as it was.
      ui.tray.tall = was;
      return close();
    }
    keep();
  }
  /// The slide makes room for the height it has now.
  function keep() {
    if (ui.tray.tall !== null) ui.tray.tall = Math.max(LEAST, ui.tray.tall);
    ui.tray.kept = ui.tray.tall;
  }
  function key(e) {
    const by = { ArrowUp: STEP, ArrowDown: -STEP }[e.key];
    if (!by) return;
    e.preventDefault();
    ui.tray.tall = Math.min(most(), tray().offsetHeight + by);
    keep();
  }
</script>

<button class="grab" bind:this={bar} aria-label="Close panel" title="Drag to make it taller or shorter, tap to close"
  onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up} onkeydown={key}
  onclick={() => dragged || close()}></button>
