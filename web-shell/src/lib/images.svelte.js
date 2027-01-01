// Everything a project holds, scans and slides alike: the lists behind the
// project page, the viewer's strip, and the button that flips between a
// patient's CT and H&E. Slides come from the slides API; scans from the
// project's DICOM archive and from the public studies it was given or, for
// the examples of a view-only site, from the list of public scans it keeps
// (/radiology/studies.json).
//
// Images are grouped by patient. A slide's patient is its `Case`; a scan's
// is its Patient ID. A scan also goes with a case-less slide whose name
// starts with the ID, as TCGA's do. Where nothing says who is who, the
// images share one unnamed group.
import { api, thumbnail } from "./api.js";
import { dated, daysBetween, inTime } from "./carry.js";
import { pairValue as pair, scanTitle } from "./cases.js";
import { href } from "./router.svelte.js";
import { scanPicture } from "./scanpicture.js";
import { publicSite, session } from "./session.svelte.js";
import { ui } from "./shell.svelte.js";

/// What a slide dragged from the strip is called while it is dragged.
export const SLIDE = "application/x-patina-slide";

export const images = $state({
  /// The project they are of, once its slides are listed.
  project: null,
  scans: [],
  /// { key, name (or null), scans, slides }, in name order.
  patients: [],
  error: null,
  /// The project that isn't there, or isn't shared with this person.
  missing: null,
  /// Its list is being read, so what is here may be old.
  loading: false,
});

let publicScans = null;
/// A view-only site's scans; none where it keeps no list.
function siteStudies() {
  publicScans ??= fetch("/radiology/studies.json")
    .then((r) => (r.ok ? r.json() : { studies: [] }))
    .then((j) => j.studies ?? [])
    .catch(() => []);
  return publicScans;
}

function siteScans(study) {
  return study.series.map((s) => ({
    kind: "scan",
    key: `idc:${s.id}`,
    project: study.project,
    label: s.label,
    name: s.label,
    detail: `${s.slices} slices`,
    patient: study.source?.case ?? null,
    /// The slide the site says is the same patient's, and its stain.
    slide: study.slide,
    slice: s.slice,
    window: s.window ?? null,
    picture: `/radiology/${encodeURIComponent(s.id)}.jpg`,
    /// Masks others published for it, with who made them.
    outlines: (s.outlines ?? []).map((o) => ({ ...o, source: `idc:${o.id}` })),
  }));
}

/// The view-only site's scan with this key, for links that name no project.
export async function siteScan(key) {
  if (!publicSite()) return null;
  return (await siteStudies()).flatMap(siteScans).find((s) => s.key === key) ?? null;
}

const lists = new Map();
/// The outlines others published for a scan of the Imaging Data Commons
/// (`idc:<series>`, also `idc-nc:` and `idc-2:`), those people made first. None
/// for another scan, or where there is no list.
export function outlinesOn(key) {
  const series = /^idc(?:-nc|-2)?:([0-9a-f-]{36})$/.exec(key ?? "")?.[1];
  if (!series) return Promise.resolve([]);
  if (!lists.has(series)) {
    const read = api(`/catalog/outlines/${series}`).then((r) => r.outlines ?? []);
    lists.set(series, read);
    // Asked for again next time.
    read.catch(() => lists.delete(series));
  }
  return lists.get(series);
}

const MODALITY = { MR: "MRI", PT: "PET", US: "Ultrasound", CR: "X-ray", DX: "X-ray", MG: "Mammogram" };
/// What a study holds besides images: masks, contours, reports, saved views.
const NOT_IMAGES = ["SEG", "RTSTRUCT", "RTPLAN", "RTDOSE", "RTRECORD", "REG", "SR", "PR", "KO", "ANN", "DOC", "FID", "M3D"];
const tag = (d, t) => d[t]?.Value?.[0];

async function archiveScans(project) {
  const list = await api(`/projects/${encodeURIComponent(project)}/dicomweb/studies?includefield=00081030`);
  return (list ?? [])
    .map((d) => {
      const modalities = (d["00080061"]?.Value ?? []).filter((m) => !NOT_IMAGES.includes(m)).map((m) => MODALITY[m] ?? m);
      const [series, count, date] = [tag(d, "00201206"), tag(d, "00201208"), tag(d, "00080020")];
      return {
        kind: "scan",
        key: `study:${tag(d, "0020000D")}`,
        project,
        label: modalities.join("/") || "Scan",
        name: tag(d, "00081030") || "Study",
        detail: [series && `${series} series`, count && `${count} images`, date?.slice(0, 4)].filter(Boolean).join(" · "),
        patient: tag(d, "00100020") || null,
        /// YYYYMMDD, to tell which scan came first. Never shown.
        date: /^\d{8}$/.test(date ?? "") ? date : null,
        picture: null,
      };
    })
    .filter((s) => s.key !== "study:undefined");
}

/// Scans of public studies: which the project has. They are read from where
/// they are published, and so are their small pictures (scanpicture.js).
async function publicScansOf(project) {
  const sets = await api(`/projects/${encodeURIComponent(project)}/scans`);
  return sets.flatMap((set) =>
    set.scans.map((s) => ({
      kind: "scan",
      key: s.key,
      /// The dataset it is of.
      of: set.catalog,
      project,
      label: MODALITY[s.modality] ?? (s.modality || "Scan"),
      name: s.name || "Series",
      detail: s.images ? `${s.images.toLocaleString("en")} image${s.images === 1 ? "" : "s"}` : "",
      patient: s.case || null,
      /// The study names them so in public: the name can be shown.
      named: !!s.case,
      picture: null,
    })),
  );
}

/// What to call a slide on the button beside "CT": its stain when known.
function stainOf(s, known) {
  const stain = known ?? pair(s, "stain") ?? s.tags?.find((t) => /^(h&e|he|ihc)$/i.test(t));
  if (stain) return /^h ?(&|and)? ?e$/i.test(stain) ? "H&E" : stain;
  if (/h&e|(^|[^a-z])he([^a-z]|$)/i.test(s.name)) return "H&E";
  return (s.channel_names?.length ?? 0) > 1 ? "Fluorescence" : "Slide";
}

const ORDINAL = new Intl.PluralRules("en", { type: "ordinal" });
const ordinal = (n) => `${n}${{ one: "st", two: "nd", few: "rd" }[ORDINAL.select(n)] ?? "th"}`;

/// Scans and slides, grouped by patient.
export function byPatient(slides, scans) {
  const groups = new Map();
  const group = (name) => {
    const key = name?.toLowerCase() ?? "";
    if (!groups.has(key)) groups.set(key, { key, name, scans: [], slides: [] });
    return groups.get(key);
  };
  for (const s of slides) {
    const scan =
      scans.find((x) => x.slide != null && String(x.slide) === String(s.id)) ??
      (s.case ? null : scans.find((x) => x.patient && s.name.toLowerCase().startsWith(x.patient.toLowerCase())));
    group(s.case ?? scan?.patient ?? null).slides.push(s);
  }
  for (const x of scans) {
    // A Patient ID that no slide here carries is not shown: a study's own
    // description names it.
    const known = x.named || (x.patient && groups.has(x.patient.toLowerCase()));
    group(known ? x.patient : null).scans.push(x);
  }
  // Scans of one patient that are listed alike are numbered, so that what
  // speaks of one can say which. Not "1 of 2": that reads as half a scan.
  // Where the dates are known the 1st is the oldest, never the newest.
  for (const g of groups.values()) {
    const of = (g.scans = inTime(g.scans));
    const said = (x) => `${x.patient}|${x.label}|${x.name}`;
    for (const x of of) {
      const alike = of.filter((y) => said(y) === said(x));
      if (alike.length < 2) continue;
      const nth = ordinal(alike.indexOf(x) + 1);
      x.which = `${nth} ${dated(alike) ? "by date" : "with this name"}`;
      const days = dated(alike) && daysBetween(alike[0], x);
      if (days) x.detail = `${x.detail} · ${days.toLocaleString("en")} day${days === 1 ? "" : "s"} after the 1st`;
    }
  }
  // Scans of patients the slides do not name stay apart from each other.
  const loose = groups.get("");
  if (loose && new Set(loose.scans.map((x) => x.patient)).size > 1) {
    groups.delete("");
    if (loose.slides.length) groups.set("", { ...loose, scans: [] });
    for (const x of loose.scans) {
      const key = `scan ${x.patient ?? x.key}`;
      if (!groups.has(key)) groups.set(key, { key, name: x.name, scans: [], slides: [] });
      groups.get(key).scans.push(x);
    }
  }
  return [...groups.values()].sort((a, b) => (a.key === "") - (b.key === "") || (a.name ?? "").localeCompare(b.name ?? "", undefined, { numeric: true }));
}

/// An image's name, numbered if another scan of the patient has the same.
export const nameOf = (image) => (image.which ? `${image.name} (${image.which})` : image.name);

/// A scan's title away from its patient's other images, as in a search.
export const titleOf = (scan) => scanTitle(scan, images.patients.find((p) => p.scans.some((s) => s.key === scan.key))?.name, nameOf(scan));

let asked = 0;
/// Read what `project` holds into `images` (and `ui.slides`).
export async function loadImages(project) {
  const mine = ++asked;
  images.loading = true;
  if (images.project !== project) Object.assign(images, { project: null, scans: [], patients: [], error: null, missing: null });
  try {
    const [found, standings, scans] = await Promise.all([
      // The full records: the plain list has only ids and names.
      api(`/projects/${encodeURIComponent(project)}/slides/query`),
      // A list without its PHI chips is still a list.
      publicSite() ? [] : api(`/projects/${encodeURIComponent(project)}/phi`).catch(() => []),
      publicSite() && session.own.includes(project)
        ? publicScansOf(project)
        : publicSite()
        ? siteStudies().then((all) => all.filter((s) => s.project === project).flatMap(siteScans))
        : Promise.all([archiveScans(project).catch(() => []), publicScansOf(project)]).then((all) => all.flat()),
    ]);
    if (mine !== asked) return;
    // The site's own list is of patients with an H&E slide.
    const known = new Set(scans.filter((x) => x.slide != null).map((x) => String(x.slide)));
    const phi = new Map(standings.map((s) => [s.slide, s]));
    const slides = found.map((s) => ({
      ...s,
      phi: phi.get(s.id)?.standing ?? null,
      /// What kinds of thing its PHI check found, in words.
      phiFound: phi.get(s.id)?.found ?? [],
      kind: "slide",
      key: String(s.id),
      label: stainOf(s, known.has(String(s.id)) ? "H&E" : null),
      case: pair(s, "case"),
      picture: thumbnail(project, s.id),
    }));
    ui.slides = slides;
    Object.assign(images, { project, scans, patients: byPatient(slides, scans), error: null });
  } catch (e) {
    if (mine !== asked) return;
    if (e.status === 404 || e.status === 403) images.missing = project;
    else images.error = String(e.message || e);
  } finally {
    if (mine === asked) images.loading = false;
  }
}

export const linkTo = (project, image) => (image.kind === "scan" ? href.scan(project, image.key) : href.slide(project, image.id));

const pictures = new Map();
/// The address of a scan's picture: a middle image, of a study's longest series.
export function pictureOf(scan) {
  if (scan.picture) return Promise.resolve(scan.picture);
  if (!scan.key.startsWith("study:")) {
    if (!pictures.has(scan.key)) pictures.set(scan.key, scanPicture(scan.key).catch(() => (pictures.delete(scan.key), null)));
    return pictures.get(scan.key);
  }
  const study = scan.key.replace(/^study:/, "");
  const base = `/projects/${encodeURIComponent(scan.project)}/dicomweb/studies/${study}/series`;
  if (!pictures.has(base)) {
    pictures.set(base, (async () => {
      const n = (d) => tag(d, "00201209") ?? 0;
      const series = (await api(`${base}?includefield=00201209`)).sort((a, b) => n(b) - n(a))[0];
      const at = `${base}/${tag(series, "0020000E")}/instances`;
      const [one] = await api(`${at}?limit=1&offset=${Math.floor(n(series) / 2)}`);
      return `/api/v1${at}/${tag(one, "00080018")}/rendered`;
    })().catch(() => null));
  }
  return pictures.get(base);
}
