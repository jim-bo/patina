// A box that is saved when it is left, such as a finding's name. A page that
// is closed or loaded again takes the box along without leaving it, so what
// was just typed is handed over first, as if it had been left. A page out of
// sight may be thrown away without a word (phones do), so there too.
//
// This has to listen before the viewer does (web/patina.js), which sends off
// what it holds in the same moments: main.js brings it in at the start.

/// The most a request may carry that outlives its page.
const MOST = 60_000;
let box = null;
let going = false;
let tooLarge = false;

const typing = (el) => el instanceof HTMLTextAreaElement || (el instanceof HTMLInputElement && !/^(checkbox|radio|range|color|file|button|submit)$/.test(el.type));
addEventListener("input", (e) => typing(e.target) && (box = e.target), true);
// Left, or taken with Enter: it was saved.
for (const done of ["change", "focusout"]) addEventListener(done, (e) => e.target === box && (box = null), true);

function handOver() {
  const el = box;
  box = null;
  if (!el?.isConnected) return;
  going = true;
  el.dispatchEvent(new Event("change", { bubbles: true }));
  going = false;
}

/// Whether a save of `body` has to outlive the page. One that is too large
/// for that makes the browser ask before the page goes.
export function outlives(body) {
  if (!going) return false;
  const fits = new Blob([JSON.stringify(body)]).size <= MOST;
  tooLarge ||= !fits;
  return fits;
}

addEventListener("beforeunload", (e) => {
  tooLarge = false;
  handOver();
  if (tooLarge) e.preventDefault();
}, true);
addEventListener("pagehide", handOver, true);
document.addEventListener("visibilitychange", () => document.visibilityState === "hidden" && handOver(), true);
