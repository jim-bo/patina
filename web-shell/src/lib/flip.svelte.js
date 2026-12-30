// Going between the images of one patient: which kinds of image there are
// (CT, PET, H&E), and what each button of the switch opens. From one scan to
// another it stays in the examination; where the files don't say which scan
// that is, it asks.
import { route, go, href, readdress } from "./router.svelte.js";
import { images, linkTo } from "./images.svelte.js";
import { viewer, run } from "./viewer.svelte.js";
import { act, tell } from "./shell.svelte.js";
import { examOf, sameExam, sameLevels } from "./exam.js";

/// The image last looked at, by patient and kind.
const last = $state({});

const scanNow = $derived(images.scans.find((s) => s.key === route.scan) ?? null);
const patientNow = $derived(
  images.patients.find((p) => p.slides.some((s) => s.key === route.slide)) ?? images.patients.find((p) => p.scans.some((s) => s.key === route.scan)) ?? null,
);
const slideNow = $derived(patientNow?.slides.find((s) => s.key === route.slide) ?? null);
const kindsNow = $derived.by(() => {
  const p = patientNow;
  if (!p?.scans.length) return [];
  const names = (list) => [...new Set(list.map((i) => i.label))];
  const scans = names(p.scans), stains = names(p.slides);
  // Many stains share one button: the strip tells them apart.
  const many = stains.length > 3;
  return [
    ...scans.map((label) => ({ label, of: p.scans.filter((s) => s.label === label) })),
    ...(many ? [{ label: "Slides", of: p.slides }] : stains.map((label) => ({ label, of: p.slides.filter((s) => s.label === label) }))),
  ];
});

export const flip = {
  get patient() { return patientNow; },
  get scan() { return scanNow; },
  get slide() { return slideNow; },
  get kinds() { return kindsNow; },
  /// The patient has a scan and a slide.
  get pair() { return !!(patientNow?.scans.length && patientNow?.slides.length); },
};

const lastOf = (list) => list.find((i) => i.key === last[`${patientNow?.key}|${i.kind}|${i.label}`]) ?? list.find((i) => i.key === last[`${patientNow?.key}|${i.kind}`]) ?? list[0];

/// Remember what is on screen.
export function remember() {
  for (const i of [scanNow, slideNow]) {
    if (!i) continue;
    last[`${patientNow?.key}|${i.kind}|${i.label}`] = i.key;
    last[`${patientNow?.key}|${i.kind}`] = i.key;
  }
}

const isNow = (i) => i.key === (i.kind === "scan" ? route.scan : route.slide);
export const shows = (kind) => kind.of.some(isNow);

/// The question which scan of a kind is meant: { label, from, of }, and
/// `answer`, which takes the scan chosen or null.
export const which = $state({ asked: null });
export function answer(image) {
  const { done } = which.asked ?? {};
  which.asked = null;
  done?.(image ?? null);
}
const ask = (label, from, of) => {
  answer(null);
  return new Promise((done) => (which.asked = { label, from, of, done }));
};
/// The scan of a kind that belongs to the examination of `from`. `alone`:
/// what to do where there is one only and nothing says that it does; it is
/// asked about too, unless this is false. Null if the person chose none.
export async function inExam(kind, from, alone = true) {
  if (kind.of[0]?.kind !== "scan" || !from || kind.of.includes(from)) return lastOf(kind.of);
  if (kind.of.length === 1 && !alone) return kind.of[0];
  const [at, ...theirs] = await Promise.all([from, ...kind.of].map(examOf));
  const same = kind.of.filter((_, i) => sameExam(at, theirs[i]));
  if (same.length) return lastOf(same);
  // Each time: an answer used again would look like a match.
  return ask(kind.label, from, kind.of);
}

/// How far the nearest slice may be from a level and still show it, in mm.
const NEAR = 10;
let landing = null;
/// Go to `mm` along the stack once the scan `to` is up, if that is the same
/// place as on the scan `from`. Resolves to whether it is.
export async function keepLevel(from, to, mm) {
  landing = null;
  if (mm == null || !sameLevels(...(await Promise.all([from, to].map(examOf))))) return false;
  landing = { key: to.key, mm };
  return true;
}
/// Where the open scan is along its stack, in mm.
export const levelNow = () => run("series.state").then((s) => s.location_mm ?? null, () => null);
/// The scan on screen is up: go to the level kept for it.
export async function land() {
  const at = landing;
  if (!at || route.scan !== at.key) return;
  landing = null;
  const s = await run("series.slice", { location_mm: at.mm }).catch(() => null);
  if (s?.location_mm != null && Math.abs(s.location_mm - at.mm) > NEAR) tell("This scan doesn't reach that level. It shows the nearest slice.");
}

/// The scan the switch leaves from: the one on screen or, from a slide, the
/// one last looked at.
const leaving = () => scanNow ?? patientNow?.scans.find((s) => s.key === last[`${patientNow.key}|scan`]) ?? null;

/// Read ahead what the patient's scans say of their examinations, where the
/// switch or a finding could have to choose.
export function readExams() {
  const scans = patientNow?.scans ?? [];
  if (scanNow && scans.length > 2) scans.forEach(examOf);
}

export async function openKind(kind) {
  const now = kind.of.find(isNow);
  if (now) return go(linkTo(route.project, now));
  const [from, at] = [leaving(), location.hash];
  const to = await inExam(kind, from, false);
  // They went elsewhere meanwhile.
  if (!to || location.hash !== at) return;
  if (to.kind === "scan" && scanNow && from === scanNow) await keepLevel(from, to, await levelNow());
  if (location.hash !== at) return;
  go(linkTo(route.project, to));
  if (to.kind === "scan" && from && !kind.of.includes(from) && kind.of.length === 1 && !sameExam(...(await Promise.all([from, to].map(examOf))))) {
    tell(`Nothing says that this ${kind.label} is of the same examination as the ${from.label}.`);
  }
}

/// The next kind along: CT, PET, H&E, and round again.
export function next() {
  const at = kindsNow.findIndex(shows);
  if (kindsNow.length > 1) openKind(kindsNow[(at + 1) % kindsNow.length]);
}

/// Side by side, or back to the slide.
export function sideBySide() {
  if (!flip.pair) return;
  if (route.slide && route.scan) return go(href.slide(route.project, route.slide));
  const p = patientNow;
  go(href.beside(route.project, (slideNow ?? lastOf(p.slides)).id, (scanNow ?? lastOf(p.scans)).key));
}

/// The patient an image is of, as the project groups them.
const patientOf = (kind, key) => images.patients.find((p) => p[kind].some((i) => i.key === key)) ?? null;

/// Side by side is one patient's. An address can name a scan of another
/// one: it leaves the slide alone and says so.
export function onePatient() {
  if (!route.slide || !route.scan) return;
  const [ofSlide, ofScan] = [patientOf("slides", route.slide), patientOf("scans", route.scan)];
  if (!ofSlide || !ofScan || ofSlide === ofScan) return;
  readdress(href.slide(route.project, route.slide));
  tell(`The scan in this link is of ${ofScan.name ?? "another patient"}, not of ${ofSlide.name ?? "this slide's patient"}. Only the slide is open.`);
}

/// Open an image from the strip or the menu: side by side, it takes its own
/// side, unless it is of another patient, whose image opens alone. In
/// Compare a click never replaces a slide: it makes the pane of one that is
/// showing the active one, and any other is dragged onto a pane.
export async function open(image) {
  if (image.kind === "slide" && viewer.page?.mode === "compare") {
    const { panes } = await run("compare.state");
    const pane = panes.findIndex((p) => String(p?.slide) === String(image.id));
    if (pane >= 0) return act("compare.select-pane", { pane });
    return tell("Both sides are full. Drag the slide onto the side it should replace.");
  }
  if (route.slide && route.scan && patientOf(`${image.kind}s`, image.key) === patientNow) {
    return go(image.kind === "scan" ? href.beside(route.project, route.slide, image.key) : href.beside(route.project, image.id, route.scan));
  }
  go(linkTo(route.project, image));
}

/// Drop a slide on the canvas at `x`, `y`: in Compare it replaces the slide
/// of the pane there, else it opens.
export async function dropped(id, x, y) {
  const image = images.patients.flatMap((p) => p.slides).find((s) => s.key === id);
  if (!image) return;
  if (viewer.page?.mode !== "compare") return open(image);
  const { panes } = await run("compare.state");
  const pane = panes.findIndex(({ rect: [l, t, w, h] }) => x >= l && x < l + w && y >= t && y < t + h);
  if (pane < 0 || String(panes[pane].slide) === String(image.id)) return;
  if ((await act("compare.open", { slide: image.id, pane })) === undefined || pane > 0) return;
  // The left one is the slide in the address. Opened from there it would end
  // the comparison with another patient's slide, so the address follows it.
  for (let i = 0; i < 200 && String(viewer.page?.place?.slide) !== String(image.id); i++) await new Promise((r) => setTimeout(r, 50));
  go(href.slide(route.project, image.id));
}
