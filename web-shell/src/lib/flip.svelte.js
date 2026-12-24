// Going between the images of one patient: which kinds of image there are
// (CT, PET, H&E), and what each button of the switch opens.
import { route, go, href } from "./router.svelte.js";
import { images, linkTo } from "./images.svelte.js";
import { viewer, run } from "./viewer.svelte.js";
import { act, tell } from "./shell.svelte.js";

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

export function openKind(kind) {
  go(linkTo(route.project, kind.of.find(isNow) ?? lastOf(kind.of)));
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

/// Open an image from the strip: side by side, it takes its own side. In
/// Compare a click never replaces a slide: it makes the pane of one that is
/// showing the active one, and any other is dragged onto a pane.
export async function open(image) {
  if (image.kind === "slide" && viewer.page?.mode === "compare") {
    const { panes } = await run("compare.state");
    const pane = panes.findIndex((p) => String(p?.slide) === String(image.id));
    if (pane >= 0) return act("compare.select-pane", { pane });
    return tell("Both sides are full. Drag the slide onto the side it should replace.");
  }
  if (route.slide && route.scan) {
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
  // The left one is the slide in the address.
  if (pane === 0) go(href.slide(route.project, image.id));
  else if (pane > 0) await act("compare.open", { slide: image.id, pane });
}
