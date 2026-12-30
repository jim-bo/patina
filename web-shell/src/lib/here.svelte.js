// Who has the open slide on screen now, where they look and point, and
// following one of them. A WebSocket carries it both ways; nothing is kept.
import { route } from "./router.svelte.js";
import { run, viewer } from "./viewer.svelte.js";
import { isGuest, session } from "./session.svelte.js";
import { me, nameOf, sharingOn } from "./sharing.svelte.js";
import { tell as notice } from "./shell.svelte.js";

const HIDE = "patina-hide-my-pointer";
/// At most this often is what I look at sent.
const EVERY = 100;
/// A pointer that rests this long is no longer shown.
const RESTS = 10_000;
/// Cells saved this soon after a slide was opened were read with it.
const JUST_READ = 5000;

const hidden = () => {
  try {
    return localStorage.getItem(HIDE) === "1";
  } catch {
    return false;
  }
};

export const here = $state({
  /// This window's id on the server, and everyone else's windows.
  you: null,
  windows: [],
  /// The id of the window followed.
  following: null,
  /// Others may see where I look and point.
  shown: !hidden(),
  /// What the page's cards cover of the canvas, from each side.
  pad: { left: 0, right: 0, top: 0, bottom: 0 },
  /// The same, with the card of what is selected, for which the canvas
  /// doesn't always make room.
  cover: { left: 0, right: 0, top: 0, bottom: 0 },
  /// Agents at work on the slide's notes: { id, agent }.
  agents: [],
});

export function setShown(on) {
  here.shown = on;
  try {
    on ? localStorage.removeItem(HIDE) : localStorage.setItem(HIDE, "1");
  } catch {} // private windows: for this page only
  tellThem();
}

/// One for each person, not me: the window that shows most.
export function people() {
  const best = new Map();
  for (const w of here.windows) {
    if (w.user.login === me()) continue;
    const was = best.get(w.user.login);
    const worth = (x) => (x.id === here.following ? 4 : 0) + (x.pointer ? 2 : 0) + (x.view ? 1 : 0);
    if (!was || worth(w) > worth(was)) best.set(w.user.login, w);
  }
  return [...best.values()].sort((a, b) => nameOf(a.user).localeCompare(nameOf(b.user)));
}
export const followed = () => here.windows.find((w) => w.id === here.following) ?? null;

let socket = null;
let pointer = null;
let resting = null;
let sent = "";
let due = null;
/// The slide joined last, which the viewer still holds when it is joined again.
let last = null;

/// The slide's place on the canvas: its rectangle, middle and zoom.
export function place() {
  const p = viewer.page;
  const rect = p?.parts?.slide, view = p?.place?.view;
  if (!rect || !view || p.place.slide !== route.slide) return null;
  const [cx, cy, zoom] = view;
  return { rect, cx, cy, zoom, mx: (rect[0] + rect[2]) / 2, my: (rect[1] + rect[3]) / 2 };
}
/// Where a point of the slide is on the canvas.
export const toScreen = (at, [x, y]) => [at.mx + (x - at.cx) * at.zoom, at.my + (y - at.cy) * at.zoom];
const toSlide = (at, [x, y]) => [at.cx + (x - at.mx) / at.zoom, at.cy + (y - at.my) / at.zoom];

function look() {
  const at = here.shown && !document.hidden ? place() : null;
  const msg = {};
  if (here.following) msg.following = here.following;
  if (!at) return msg;
  // Two who follow each other would chase each other's screens.
  // The part nothing covers is what fills the clear part of theirs.
  const [x0, y0, x1, y1] = at.rect, { left, top, right, bottom } = here.pad;
  if (!here.following) msg.view = [...toSlide(at, [x0 + left, y0 + top]), ...toSlide(at, [x1 - right, y1 - bottom])].map(Math.round);
  if (pointer) msg.pointer = toSlide(at, pointer).map((v) => Math.round(v * 10) / 10);
  return msg;
}
/// Send what changed, soon: what is sent is the newest by then.
export function tellThem() {
  due ??= setTimeout(() => {
    due = null;
    const text = JSON.stringify(look());
    if (socket?.readyState !== WebSocket.OPEN || text === sent) return;
    sent = text;
    socket.send(text);
  }, EVERY);
}

/// The mouse is over the slide at `xy` of the canvas, or not (null).
export function point(xy) {
  const at = xy && place();
  const [x, y] = xy ?? [];
  pointer = at && x >= at.rect[0] && x <= at.rect[2] && y >= at.rect[1] && y <= at.rect[3] ? xy : null;
  clearTimeout(resting);
  if (pointer) resting = setTimeout(() => point(null), RESTS);
  tellThem();
}

/// Be on `slide` of `project` until the returned function is called.
export function join(project, slide) {
  if (!project || !slide || !sharingOn() || !session.me || isGuest()) return () => {};
  let left = false;
  let again = null;
  let wait = 1000;
  // Nobody tells a window what was saved while it was away: it looks then.
  const key = `${project}/${slide}`;
  let missed = key === last;
  last = key;
  const began = Date.now();
  const saved = (what, fingerprint) => window.wasmBindings?.patina_saved_elsewhere(project, slide, what, fingerprint ?? undefined);
  const url = new URL(`/api/v1/projects/${encodeURIComponent(project)}/slides/${encodeURIComponent(slide)}/here`, location.href);
  url.protocol = url.protocol.replace("http", "ws");
  function open() {
    const ws = new WebSocket(url);
    socket = ws;
    ws.onopen = () => {
      sent = "";
      tellThem();
      if (missed || Date.now() - began > JUST_READ) saved("check-detections");
      missed = true;
    };
    ws.onmessage = (e) => {
      if (left) return;
      wait = 1000;
      const { you, windows, changed } = JSON.parse(e.data);
      if (changed) return saved(changed.what, changed.fingerprint);
      Object.assign(here, { you, windows });
      keepUp();
    };
    ws.onclose = () => {
      if (left) return;
      Object.assign(here, { you: null, windows: [] });
      stopFollowing();
      // A server from before this refuses at once, so ask ever less often.
      again = setTimeout(open, wait);
      wait = Math.min(wait * 2, 60_000);
    };
  }
  open();
  const seen = () => tellThem();
  document.addEventListener("visibilitychange", seen);
  return () => {
    left = true;
    clearTimeout(again);
    document.removeEventListener("visibilitychange", seen);
    socket?.close();
    socket = null;
    pointer = null;
    Object.assign(here, { you: null, windows: [], following: null, agents: [] });
  };
}

let shows = "";
/// Show what the followed person's window shows.
function keepUp() {
  if (!here.following) return;
  const w = followed();
  if (!w?.view) {
    const name = w ? nameOf(w.user) : null;
    stopFollowing();
    return notice(name ? `${name}'s view is no longer shown, so you stopped following` : "They left this slide, so you stopped following");
  }
  const now = w.view.join();
  if (now === shows) return;
  shows = now;
  run("view.set", { region: [...w.view] }).catch(() => {});
}
export function follow(w) {
  here.following = w.id;
  shows = "";
  keepUp();
  tellThem();
}
export function stopFollowing() {
  if (!here.following) return;
  here.following = null;
  tellThem();
}

/// Agents that have an open session of notes on the slide.
export async function loadAgents() {
  const d = await run("notes.list", {}).catch(() => null);
  here.agents = (d?.sessions ?? []).filter((s) => s.status === "live" && s.source !== "person").map((s) => ({ id: s.id, agent: s.agent }));
}
