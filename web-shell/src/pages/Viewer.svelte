<script>
  // The viewer, the same for a slide and a scan (CT, MR, PET), or one of
  // each side by side: Patina's Rust canvas fills the window, and the HTML around
  // it floats on top. Five tasks (Look, Annotate, Cells, Compare, Review)
  // decide what the one card on the left holds; the selected annotation's
  // details float on the right; the project's slides run along the bottom;
  // overview and zoom sit bottom right; "Find anything" (Ctrl/Cmd+K) top
  // right stands in for menus. On a phone the tasks sit along the bottom,
  // each opening a sheet over the lower part of the slide.
  //
  // Everything that changes the slide runs a registry command through
  // window.patina, so agents, the desktop app and this page share one set
  // of actions. Panel contents live in ../parts and don't know where they
  // are placed.
  import { untrack } from "svelte";
  import { route, href, replaceView, replaceGene, replaceChannels, replaceCompare, replaceSlice, readdress, classicViewer, catalogPage } from "../lib/router.svelte.js";
  import { api } from "../lib/api.js";
  import { checks as slideChecks, isBlind, loadChecks, waits } from "../lib/checks.svelte.js";
  import { checksOf } from "../lib/scanruns.svelte.js";
  import { session, signOut, displayName, viewOnly, publicSite, hasOwn, signInUrl, saysViewOnly } from "../lib/session.svelte.js";
  import { viewer, startViewer, show, sameWindow, run, reason, isOn } from "../lib/viewer.svelte.js";
  import { ui, drawn, qcOutlines, act, openNote, say, sayUnsaved, elsewhere, unlock, lockedPassed, stepped, closeProblem, countsText, drawnText, messages, closeMessage, tasks, scanOnly as onlyScan, TITLE, setTask, selectedFeature, isLocked, hasCells, areTiles, multichannel } from "../lib/shell.svelte.js";
  import { usage, countsUsage, startUsage, closeNotice } from "../lib/usage.svelte.js";
  import { hf, loadAccount, closed } from "../lib/huggingface.svelte.js";
  import { applyGeneLink } from "../lib/gene-link.js";
  import Icon from "../parts/Icon.svelte";
  import Eye from "../parts/Eye.svelte";
  import Tools from "../parts/Tools.svelte";
  import History from "../parts/History.svelte";
  import Zoom from "../parts/Zoom.svelte";
  import Overview from "../parts/Overview.svelte";
  import Annotations from "../parts/Annotations.svelte";
  import Predictions from "../parts/Predictions.svelte";
  import SlideQc from "../parts/SlideQc.svelte";
  import CellSets from "../parts/CellSets.svelte";
  import CellTypes from "../parts/CellTypes.svelte";
  import Found from "../parts/Found.svelte";
  import ColorBy from "../parts/ColorBy.svelte";
  import Channels from "../parts/Channels.svelte";
  import Details from "../parts/Details.svelte";
  import PhiChip from "../parts/PhiChip.svelte";
  import { toDecide } from "../lib/phi.js";
  import Slides from "../parts/Slides.svelte";
  import Compare from "../parts/Compare.svelte";
  import Explore from "../parts/Explore.svelte";
  import Neighbourhoods from "../parts/Neighbourhoods.svelte";
  import Spatial from "../parts/Spatial.svelte";
  import Gating from "../parts/Gating.svelte";
  import CellCard from "../parts/CellCard.svelte";
  import CellTable from "../parts/CellTable.svelte";
  import Classify from "../parts/Classify.svelte";
  import Here from "../parts/Here.svelte";
  import { here, join, loadAgents, point, stopFollowing, tellThem } from "../lib/here.svelte.js";
  import Pointers from "../parts/Pointers.svelte";
  import AreaBox from "../parts/AreaBox.svelte";
  import Reading from "../parts/Reading.svelte";
  import Review from "../parts/Review.svelte";
  import Detect from "../parts/Detect.svelte";
  import Finding from "../parts/Finding.svelte";
  import { askDetection, canDetect } from "../lib/detection.svelte.js";
  import Palette from "../parts/Palette.svelte";
  import Still from "../parts/Still.svelte";
  import Contrast from "../parts/Contrast.svelte";
  import Flip from "../parts/Flip.svelte";
  import Gestures from "../parts/Gestures.svelte";
  import { scanTitle } from "../lib/cases.js";
  import { images, loadImages, nameOf, titleOf, outlinesOn, siteScan, SLIDE } from "../lib/images.svelte.js";
  import { reads } from "../lib/reading.svelte.js";
  import { flip, remember, readExams, land, next, onePatient, sideBySide, dropped } from "../lib/flip.svelte.js";
  import { inCatalog } from "../lib/catalog.svelte.js";
  import ViewOnlyWhy from "../parts/ViewOnlyWhy.svelte";
  import { onScreen, offScreen } from "../lib/news.svelte.js";
  import { places } from "../lib/places.svelte.js";
  import Tour from "../parts/Tour.svelte";
  import Grab from "../parts/Grab.svelte";
  import TopTiles from "../parts/TopTiles.svelte";
  import InHand from "../parts/InHand.svelte";
  import "../lib/swipes.js";
  import WhichScan from "../parts/WhichScan.svelte";
  import { tour, isGuide } from "../lib/tour.svelte.js";
  import AskAccess from "../parts/AskAccess.svelte";
  import Share from "../parts/Share.svelte";
  import { sharingOn } from "../lib/sharing.svelte.js";
  import AddTo from "../parts/AddTo.svelte";
  import Findings from "../parts/Findings.svelte";
  import AgentMarks from "../parts/AgentMarks.svelte";
  import { agentMarks, readAgentMarks, hideAgentMarks } from "../lib/agentmarks.svelte.js";
  import Outlines from "../parts/Outlines.svelte";
  import Anatomy from "../parts/Anatomy.svelte";
  import Features from "../parts/Features.svelte";
  import ScanCheck from "../parts/ScanCheck.svelte";
  import { findings, mine, SHAPES, loadFindings, onScan, pick as pickFinding, findingOf, scanDrawn, slideDrawn, arrive, settled, stop as stopFinding } from "../lib/findings.svelte.js";
  import { enter, entered, zoomed, left as leftSlide, crossing, touches } from "../lib/through.svelte.js";
  import { WORD, choose, dismiss, noticed, restore } from "../lib/gestures.svelte.js";

  // The keys as this computer writes them.
  const FIND_KEYS = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘K" : "Ctrl+K";

  let { projects, forAgent = false } = $props();
  let canvas, root;
  let stage = $state({ w: 0, h: 0 });
  // How wide the buttons beside the name are, on a phone.
  let beside = $state(46);
  let opening = $state(false);
  // What the address asks for that isn't there, "project" or "slide", or a
  // "scan" that can't be opened. Then why, and how often it was tried again.
  let missing = $state(null);
  let why = $state("");
  let again = $state(0);
  let sharingNow = $state(false);
  let acctOpen = $state(false);
  // The slide name opens a menu: the way out, and the project's other slides.
  let slideMenu = $state(false);
  let open = $state({ find: true, agent: true, check: true, stored: true, anatomy: true, features: true, pub: true, scan: true, ann: true, qc: true, cells: true, pred: true, image: true });

  // What is on screen: a slide, a scan, or a scan with a slide beside it.
  const both = $derived(!!(route.slide && route.scan));
  const scanOnly = $derived(onlyScan());

  /// What the viewer opens for a scan's key. A view-only site keeps the
  /// slice headers of the public series it links to, so the first slice
  /// shows without reading every file; its own list says where to start.
  async function scanAt({ scan: key, project, series, slice, window: wl, visit }) {
    const link = [key, slice, wl, visit].join();
    if (key.startsWith("study:")) return { key, series, slice, link, window: wl, open: { project, study: key.slice(6), ...(series ? { series } : {}) } };
    const site = await siteScan(key);
    const index = site ? { index: `/radiology/${key.replace(/^idc:/, "")}.json` } : {};
    const start = { slice: site?.slice, window: site?.window && [...site.window] };
    return { key, slice, link, window: wl, start, open: { source: key, ...index } };
  }

  /// Whether the project, or the slide in it, isn't there for this person.
  async function notThere(project, slide) {
    const at = `/projects/${encodeURIComponent(project)}/slides`;
    const list = await api(at).catch((e) => (e.status === 404 || e.status === 403 ? null : []));
    if (!list) return "project";
    return list.length && !list.some((x) => String(x.id) === String(slide)) ? "slide" : null;
  }

  // Before the first visit, for the browser's agent.
  $effect(() => {
    if (forAgent && canvas) startViewer(canvas).catch(() => {});
  });

  // Start the wasm on first visit, then follow the address bar.
  $effect(() => {
    if (route.name !== "viewer" || !canvas) return;
    const at = { project: route.project, slide: route.slide, view: route.view, note: route.note, check: route.check, scan: route.scan, series: route.series, slice: route.slice, window: route.window, visit: route.visit };
    again;
    let left = false;
    opening = true;
    missing = null;
    (async () => {
      if (at.scan && !at.project) {
        // A link to a scan alone: go to the patient it belongs to.
        const site = await siteScan(at.scan);
        if (left) return;
        if (site) {
          const q = [at.slice != null && `slice=${at.slice}`, at.window && `window=${at.window.join()}`].filter(Boolean).join("&");
          return readdress(href.scan(site.project, at.scan) + (q ? `?${q}` : ""));
        }
      }
      const scan = at.scan ? await scanAt(at) : null;
      await startViewer(canvas);
      if (left) return;
      await show({ project: at.project, slide: at.slide, view: at.view, scan });
      if (left) return;
      if (at.slide) onScreen(at.project, at.slide);
      // From one check to the next the sheet stays as it is.
      if (at.note || (at.check && !(ui.task === "review" && (!ui.phone || ui.sheet)))) setTask("review");
      opening = false;
    })().catch(async (e) => {
      if (left) return;
      const gone = at.slide ? await notThere(at.project, at.slide) : null;
      if (left) return;
      // As it is now: `viewer.page` hears of it a little later.
      const now = window.patina?.page?.();
      if (gone) missing = gone;
      else if (at.scan && !at.slide && !now?.series) {
        // The canvas still has the image before, which can be of someone else.
        why = String(e?.message || e);
        missing = "scan";
      } else {
        // The slide is up by itself: the address and the cards say so too.
        if (at.scan && !now?.series && now?.place?.slide === at.slide) {
          console.warn(e);
          say(`${flip.scan ? `“${nameOf(flip.scan)}”` : "The scan"} can't be opened: its images could not be loaded. The slide is shown by itself.`);
          return readdress(href.slide(at.project, at.slide));
        }
        say(e);
      }
      opening = false;
    });
    return () => (left = true);
  });

  // One that an agent asked for says it here: the page went nowhere.
  const scanFailed = $derived(viewer.page?.series_failed ?? null);
  $effect(() => {
    if (scanFailed && !untrack(() => opening || route.scan)) untrack(() => say(scanFailed, null));
  });

  // Until the viewer draws the first image, a still of it is in its place
  // (a preview). It goes once the viewer's own is sharp, soon after the
  // image opens at the latest, or as soon as someone moves it.
  let still = $state(true);
  let previewed = $state(false);
  $effect(() => {
    if (!still || route.name !== "viewer" || opening || viewer.status !== "ready") return;
    const until = performance.now() + 1500;
    let going = true;
    (async () => {
      while (going && performance.now() < until) {
        if (!(await window.patina.state().catch(() => null))?.tiles_loading) break;
        await new Promise((r) => setTimeout(r, 50));
      }
      if (going) still = false;
    })();
    return () => (going = false);
  });
  const loadedPart = $derived(viewer.total && viewer.loaded ? Math.min(100, Math.round((100 * viewer.loaded) / viewer.total)) : null);
  const lift = () => { if (!opening) still = false; };

  // Leaving the slide, or the page: what others did meanwhile is seen.
  $effect(() => {
    if (route.name !== "viewer" || !route.slide) return;
    const [project, slide] = [route.project, route.slide];
    const hide = () => offScreen(project, slide);
    addEventListener("pagehide", hide);
    return () => (removeEventListener("pagehide", hide), untrack(hide));
  });

  // What workflows ask a person about the slide.
  $effect(() => {
    if (route.name === "viewer") void [route.project, route.slide, untrack(() => loadChecks(route.project, route.slide))];
  });
  // While someone judges areas, what slide QC outlined would give them away.
  let kept = false;
  $effect(() => {
    if (route.name !== "viewer" || viewer.page?.place?.slide !== route.slide || !viewer.page?.place?.view) return;
    const blind = isBlind(slideChecks.list);
    untrack(() => {
      if (blind && isOn("view.qc-outlines")) {
        kept = true;
        void act("view.qc-outlines", { on: false });
      } else if (!blind && kept && slideChecks.of === `${route.project}/${route.slide}`) {
        kept = false;
        void act("view.qc-outlines", { on: true });
      }
    });
  });
  const toAnswer = $derived(slideChecks.list.filter((c) => c.may_answer && waits(c)).length);

  // Who else is on the slide, and what they see of me.
  $effect(() => {
    if (route.name !== "viewer" || opening || !route.slide || !project) return;
    const [p, slide] = [route.project, route.slide];
    return untrack(() => join(p, slide));
  });
  $effect(() => {
    viewer.page?.slide?.notes_rev;
    if (route.slide && !opening && sharingOn()) untrack(loadAgents);
  });
  const mouse = (e) => {
    if (e.pointerType === "touch") return;
    const box = canvas.getBoundingClientRect();
    point([e.clientX - box.left, e.clientY - box.top]);
  };
  /// Moving the view oneself ends following.
  const ownMove = (e) => here.following && e.target.closest?.(".stage, .corner") && stopFollowing();
  const MOVES = new Set(["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "+", "=", "-", "0", "1"]);
  const ownKey = (e) => here.following && MOVES.has(e.key) && !e.target.closest?.("input, textarea, select") && stopFollowing();

  $effect(() => {
    const unsaved = viewer.page?.unsaved ?? null;
    untrack(() => sayUnsaved(unsaved));
  });

  // A catalog slide whose close-ups are not stored, in a month whose budget
  // for preparing them is spent: say why zooming in stays blurred.
  let paused = $state(null);
  $effect(() => {
    const slide = catalogPage(route.project) && route.slide;
    paused = null;
    if (!slide) return;
    api(`/images/${slide}/ready`)
      .then((r) => { if (route.slide === slide && r.paused && !r.full) paused = r; })
      .catch(() => {});
  });

  // On a public site: the image id of the slide on screen, when it is one
  // that a signed-in person can put in a project of their own.
  const home = $derived(publicSite() && !hasOwn() ? "All examples" : "Home");
  let addable = $state(null);
  let adding = $state(null);
  $effect(() => {
    const uri = hasOwn() && viewOnly() && ui.slides.find((s) => s.key === String(route.slide))?.uri;
    const image = uri && uri.match(/\/images\/([0-9a-f]{20})$/)?.[1];
    addable = null;
    if (image) inCatalog(image).then((yes) => { if (yes && ui.slides.find((s) => s.key === String(route.slide))?.uri === uri) addable = image; });
  });

  // On a site that counts usage (patina.bio): where people look.
  let counting = false;
  $effect(() => {
    if (counting || viewer.status !== "ready") return;
    counting = true;
    startUsage(root);
  });

  // The project's scans and slides, for the strip, the switch between
  // them, Compare and the image's name.
  $effect(() => {
    if (route.name === "viewer" && route.project) loadImages(route.project);
  });
  // Findings, read again on coming back to the window: others add to them.
  const readFindings = () => route.name === "viewer" && route.project && !findings.drawing && loadFindings(route.project);
  $effect(() => {
    route.name, route.project;
    untrack(readFindings);
  });
  $effect(() => {
    route.slide, route.scan;
    untrack(() => findings.drawing && stopFinding());
  });
  // Their outlines on the scan, once it is up.
  const scanUp = $derived(!opening && !!route.scan && !!viewer.page?.series && !viewer.page.series.opening);
  const outlines = $derived(scanUp ? JSON.stringify([route.scan, onScan()]) : "");
  $effect(() => {
    if (outlines) run("series.marks", { marks: JSON.parse(outlines)[1] }).catch(say);
  });
  // What an agent outlined on the scan: read again when it changes.
  const agentKey = $derived(scanUp ? `${route.scan}|${viewer.page.series.marks.agent?.n ?? 0}` : "");
  $effect(() => {
    agentKey;
    untrack(() => readAgentMarks(agentKey));
  });
  // And what others have outlined on it. Asked for again on coming back to
  // the scan, which changes nothing there.
  // Those only software made are read when asked for (`asked`).
  let listed = $state({ scan: null, outlines: [], asked: [] });
  const scanKey = $derived(scanUp ? route.scan : "");
  $effect(() => {
    const scan = scanKey;
    if (!scan || untrack(() => listed.scan) === scan) return;
    listed = { scan, outlines: [], asked: [] };
    // One of a project read independently keeps others' outlines to itself.
    if (reads(route.project)) return;
    outlinesOn(scan)
      .then((outlines) => listed.scan === scan && (listed.outlines = outlines))
      .catch(() => say("Couldn't look up the outlines published for this scan. Open it again to retry."));
  });
  const published = $derived.by(() => {
    if (!scanUp) return [];
    const own = flip.scan?.key === route.scan ? (flip.scan.outlines ?? []) : [];
    const more = listed.scan === route.scan ? listed.outlines : [];
    return [...own, ...more.filter((o) => !own.some((x) => x.source === o.source))];
  });
  const publishedOf = $derived(scanUp ? JSON.stringify([route.scan, published.filter((o) => !o.software || listed.asked.includes(o.source)).map((o) => o.source), published.filter((o) => o.software).map((o) => [o.source, o.title])]) : "");
  $effect(() => {
    if (!publishedOf) return;
    const [, sources, software] = JSON.parse(publishedOf);
    run("series.outlines", { sources, listed: true, software }).catch(say);
  });
  const askOutlines = (source, on) => (listed.asked = on ? [...listed.asked, source] : listed.asked.filter((s) => s !== source));
  // Those stored with the scan come by themselves.
  const storedMasks = $derived(scanUp ? (viewer.page.series.outlines ?? []).filter((m) => m.stored).length : 0);
  // Whether a model has outlined the anatomy on this CT, or may. Only for a
  // scan in the project's own archive, which the server can read.
  let anatomy = $state(null);
  const ctKey = $derived(scanUp && route.project && route.scan?.startsWith("study:") && viewer.page.series.modality === "CT" ? `${route.project} ${route.scan} ${viewer.page.series.current}` : "");
  async function readAnatomy() {
    const key = ctKey;
    if (!key) return (anatomy = features = checks = null);
    const on = await run("series.state");
    const study = route.scan.slice(6);
    const r = await api(`/projects/${encodeURIComponent(route.project)}/anatomy?study=${study}`);
    if (key !== ctKey) return;
    const at = r.series.find((x) => x.series === on.series_instance_uid);
    anatomy = at && (r.allowed || at.outlined) ? { ...at, allowed: r.allowed } : null;
    features = null;
    if (at) await readFeatures().catch(() => (features = null));
    checks = at ? await checksOf(route.project, `${route.scan}/${at.series}`).catch(() => null) : null;
  }
  // The workflows in which a person checks the outlines on this scan.
  let checks = $state(null);
  // What can be measured in the outlines stored with it, and what was.
  let features = $state(null);
  async function readFeatures() {
    const key = ctKey;
    const { series_instance_uid: series } = await run("series.state");
    const study = route.scan.slice(6);
    const r = await api(`/projects/${encodeURIComponent(route.project)}/features/${study}/${series}`);
    if (key !== ctKey) return;
    features = r.measured.length || (r.allowed && r.outlines.length) ? { ...r, study, series } : null;
  }
  $effect(() => {
    ctKey;
    untrack(() => readAnatomy().catch(() => (anatomy = null)));
  });
  // What was drawn or clicked, on either image.
  const scanMarks = $derived(viewer.page?.series?.marks);
  const drawnNow = $derived(scanMarks?.drawn?.n), pickedNow = $derived(scanMarks?.picked?.n);
  $effect(() => {
    if (drawnNow) untrack(() => scanDrawn(scanMarks.drawn));
  });
  $effect(() => {
    if (pickedNow) untrack(() => pickFinding(scanMarks.picked.id?.split("/")[0] ?? null));
  });
  $effect(() => {
    ui.features;
    untrack(slideDrawn);
  });
  const selKey = $derived(selectedFeature()?.id);
  $effect(() => {
    if (!selKey) return;
    const f = findingOf(selKey);
    if (f) findings.picked = f.id;
  });
  // The image a finding's button led to is up.
  $effect(() => {
    ui.featuresOf, findings.list.length;
    if (!opening && (scanUp || route.slide)) untrack(() => { land(); arrive(); settled(); });
  });
  // The slide's tool was put away: the finding is not being drawn any more.
  $effect(() => {
    const d = findings.drawing;
    if (d?.on !== "slide" || drawing) return;
    const t = setTimeout(() => findings.drawing === d && (findings.drawing = null), 1500);
    return () => clearTimeout(t);
  });
  $effect(() => {
    images.patients, route.slide, route.scan;
    untrack(() => { onePatient(); remember(); readExams(); });
    ui.hint = null;
  });
  // What this browser chose for scrolling and dragging before.
  $effect(() => {
    if (viewer.status === "ready") restore();
  });
  const project = $derived(projects.find((p) => p.id === route.project));
  // The way out: back to the project's slides (where Home and, on the
  // view-only site, the front page are one more step away).
  const backTo = $derived(route.project && !isGuide(route.project) ? href.project(route.project) : href.home());
  const backLabel = $derived(route.project && !isGuide(route.project) ? `Back to ${project?.name ?? "the project"}` : "Back to Home");
  const seriesName = $derived(viewer.page?.series?.series?.[viewer.page?.series?.current] ?? "");
  const scanName = $derived(flip.scan ? titleOf(flip.scan) : seriesName);
  // Which of the scans with its name: on the line above, where it isn't cut off.
  const numbered = $derived(scanOnly && !missing && flip.scan && flip.scan.name !== flip.scan.label ? flip.scan.which : null);
  const slideName = $derived(missing && missing !== "scan" ? "" : both ? (flip.patient?.name ?? `${flip.scan?.label ?? "Scan"} and ${flip.slide?.label ?? "slide"}`) : scanOnly ? scanName : (ui.slides.find((s) => s.id === route.slide)?.name ?? viewer.page?.place?.slide_name ?? ""));
  // What an error now would be about. The patient is named too: two can have
  // scans of one name.
  $effect(() => {
    const image = [flip.scan, flip.slide].filter(Boolean);
    const who = flip.patient?.name;
    const name = image.map(nameOf).join(" and ") || slideName;
    // Some patients' names aren't shown: the project tells those apart.
    const of = who && who !== name ? (name.includes(who) ? "" : ` of ${who}`) : project ? ` in ${project.name}` : "";
    ui.image = name ? { scan: route.scan, slide: route.slide, name: `“${name}”${of}` } : null;
    return () => (ui.image = null);
  });
  $effect(() => {
    document.title = slideName ? `${slideName} – Patina` : "Patina";
  });

  // A note's pin was pressed on the slide.
  const pressed = $derived(viewer.page?.slide?.note_picked?.n);
  $effect(() => {
    if (pressed && !viewOnly()) untrack(() => openNote(viewer.page.slide.note_picked));
  });

  // Re-read annotations and classes only when the viewer says they changed.
  const s = $derived(viewer.page?.slide);
  const annKey = $derived(s ? `${route.slide}|${viewer.page?.place?.slide}|${s.annotations}|${s.annotations_rev}|${s.undo}|${s.redo}|${s.selected?.join(",")}` : "");
  // (Each effect below depends on its key alone: page() is a new object on
  // every change, so reading it directly would re-run them as you pan.)
  $effect(() => {
    if (!annKey || viewer.status !== "ready") {
      ui.features = [];
      ui.featuresOf = null;
      return;
    }
    const of = untrack(() => viewer.page?.place?.slide);
    run("objects.get").then((fc) => {
      if (of !== viewer.page?.place?.slide) return;
      ui.features = fc.features || [];
      ui.featuresOf = of;
    }).catch(() => {});
    run("objects.classes").then((c) => (ui.classes = c)).catch(() => {});
  });
  // The cells' summary (classes, colours, measurements) when they change.
  $effect(() => {
    void route.slide;
    if (session.me && !viewOnly()) untrack(askDetection);
  });
  const cellKey = $derived(s ? `${viewer.page?.place?.slide ?? ""}|${s.detections}|${s.cells_rev}|${s.detections_loading ? 1 : 0}|${s.measurements_pending ? 1 : 0}` : "");
  $effect(() => {
    if (!cellKey || !untrack(() => s?.detections)) {
      ui.summary = null;
      return;
    }
    // Measurements may still be on their way when the cells arrive: try
    // again a few times.
    let tries = 0, gone = false;
    const read = () =>
      run("detections.summary")
        .then((r) => !gone && (ui.summary = r))
        .catch((e) => {
          if (gone) return;
          if (++tries < 30) setTimeout(read, 1000);
          else console.warn("Patina: could not read the cells", e);
        });
    read();
    return () => (gone = true);
  });
  // Gating is for slides with markers.
  let markers = $state(false);
  const markerKey = $derived(`${route.slide}|${(s?.detections ?? 0) > 0}|${multichannel()}`);
  $effect(() => {
    markerKey;
    markers = false;
    if (!untrack(() => s?.detections && multichannel())) return;
    run("multiplex.markers").then((r) => (markers = (r.markers ?? []).length > 0)).catch(() => {});
  });

  // Zooming into a slide's box on the scan opens the slide, and zooming
  // back out returns to the scan.
  const boxed = $derived(scanOnly && scanUp && !findings.drawing ? (scanMarks?.inside ?? null) : null);
  $effect(() => {
    if (boxed) untrack(() => enter(boxed));
  });
  const slideUp = $derived(!opening && !!route.slide && viewer.page?.place?.slide === route.slide && !!viewer.page?.place?.view);
  $effect(() => {
    route.slide, route.scan;
    if (slideUp) untrack(entered);
    untrack(leftSlide);
  });
  const slideZoom = $derived(slideUp ? viewer.page.place.view[2] : null);
  $effect(() => {
    if (slideZoom && s?.size) untrack(() => zoomed(slideZoom, s.size, [stage.w - pad.left - pad.right, stage.h - pad.top - pad.bottom]));
  });

  // The view in the address bar, for reload and shared links.
  $effect(() => {
    const v = viewer.page?.place?.view;
    if (v && route.name === "viewer" && route.slide && !opening) replaceView(v);
  });
  // And the slide it is compared with, which a link brings back.
  const otherSlide = $derived(viewer.page?.mode === "compare" ? (viewer.page.panes?.find((p) => p.pane === 1)?.slide ?? null) : null);
  const otherAt = $derived(otherSlide ? JSON.stringify([otherSlide, viewer.page.panes.find((p) => p.pane === 1).view, viewer.page.link]) : null);
  let bringing = $state(false);
  async function compareWith(id, { view, link }) {
    route.compare = null;
    if (id === route.slide) return;
    bringing = true;
    try {
      if (id !== otherSlide) {
        if ((await act("compare.open", { slide: id, pane: 1 })) === undefined) return;
        if (ui.phone) await act("compare.layout", { rows: 2, cols: 1 });
        for (let i = 0; i < 100 && otherSlide !== id; i++) await new Promise((r) => setTimeout(r, 50));
      }
      if (!view || otherSlide !== id) return;
      // Where it was, and only then linked, or it would move to the first.
      await run("compare.link", { mode: "off" });
      await run("compare.view", { pane: 1, center_px: view.slice(0, 2), zoom: view[2] });
      if (!link || link === "off") return;
      // What lined them up isn't in the address, and may not be kept here.
      const pair = [id, route.slide].sort().join();
      if (link === "registered" && !(await run("compare.state")).registrations.some((r) => [r.fixed, r.moving].map(String).sort().join() === pair)) {
        return say("The slides in this link moved together through a registration that isn't kept here. They are where they were, but not linked.", null);
      }
      await run("compare.link", { mode: link });
    } catch (e) {
      say(e);
    } finally {
      bringing = false;
    }
  }
  $effect(() => {
    if (slideUp && !route.scan && route.compare) untrack(() => compareWith(route.compare, $state.snapshot(route.compareAt)));
  });
  $effect(() => {
    if (slideUp && route.name === "viewer" && !route.scan && !route.compare && !bringing) replaceCompare(...JSON.parse(otherAt ?? "[null]"));
  });

  // And a scan's slice, with its window once that isn't the one it opened
  // with. An Auto window settles by itself, which changes nothing here.
  const slices = $derived(scanUp && viewer.page.series.slices ? viewer.page.series : null);
  const sliceAt = $derived(slices ? JSON.stringify([route.scan, slices.uids.length > 1 ? slices.uids[slices.current] : null, slices.slice, slices.window, slices.preset]) : "");
  const openedWith = new Map();
  $effect(() => {
    if (!sliceAt || route.name !== "viewer") return;
    const [scan, series, slice, window, preset] = JSON.parse(sliceAt);
    const key = `${scan}/${series}`;
    if (!openedWith.has(key)) openedWith.set(key, untrack(() => route.window) ? null : { window, preset });
    const first = openedWith.get(key);
    const unchanged = !!first && first.preset === preset && (preset === "Auto" || sameWindow(first.window, window));
    // Not for each slice gone through: browsers limit how often it changes.
    const t = setTimeout(() => replaceSlice({ slice, window: unchanged ? null : window, series }), 200);
    return () => clearTimeout(t);
  });

  // On a site that keeps no changes, the address holds the gene that the
  // cells are coloured by, so a reload or a copied link shows it again.
  // Elsewhere it is saved with the cells.
  const counted = $derived((s?.genes ?? 0) > 0 ? viewer.page.place?.slide : null);
  const gene = $derived.by(() => {
    const by = s?.color_by;
    if (!by) return null;
    const name = (g) => g.column.match(/^Gene: (.+)$/)?.[1] ?? "";
    if (!by.with?.length) return name(by) || null;
    // Each at the place of its colour, so a link shows it in the same one:
    // "MLANA,,COL6A1" leaves the second colour out.
    const at = [];
    for (const g of [by, ...by.with]) at[g.color] = name(g);
    return Array.from(at, (n) => n ?? "").join(",");
  });
  async function showGenes(slide, names) {
    // Of several, one that this panel lacks doesn't take the others with it.
    const hasGene = async (g) => !!g && (names.length < 2 || g.startsWith("Gene: ") || (await run("genes.list", { search: g, limit: 50 })).found.some((f) => f.name === g || f.id === g));
    const image = ui.image;
    try {
      await applyGeneLink({
        names,
        hasGene,
        apply: (args) => run("detections.color-by", args),
        active: () => asked === slide,
      });
    } catch (e) {
      if (asked === slide) say(e, image);
    }
  }
  // The slide whose gene was asked for, and whether it came.
  let asked = null, came = false, visited = 0, before = null;
  $effect(() => {
    if (!publicSite() || opening || !counted || String(counted) !== route.slide) return;
    // Another slide, or an address with other genes for this one.
    const anew = visited !== route.visit && route.gene && route.gene !== untrack(() => gene);
    visited = route.visit;
    if (asked !== counted || anew) {
      before = anew && asked === counted ? gene : null;
      asked = counted;
      came = !route.gene;
      // Two genes of one name are told apart by their whole column.
      const names = (route.gene ?? "").split(",").slice(0, 5).map((g) => (/[( ]/.test(g) ? `Gene: ${g}` : g));
      if (names.some(Boolean)) untrack(() => showGenes(counted, names));
    }
    came ||= !!gene && gene !== before;
    if (came) replaceGene(gene);
  });

  // On a site that keeps no changes, the address also holds the channels that
  // show and their colours, once they aren't those the slide opens with.
  const channelsNow = $derived(
    viewOnly() && !opening && route.slide && viewer.page?.place?.slide === route.slide
      ? (s?.display?.channels ?? []).map((c, i) => c.visible && `${i}:${c.color.replace("#", "")}`).filter(Boolean).join() || (multichannel() ? "none" : null)
      : null,
  );
  // The slide they are of, what it opened with, and the link followed.
  let channelsOf = null, opened = null, followed = null, following = $state(false);
  async function showChannels(text) {
    following = true;
    const want = new Map(text === "none" ? [] : text.split(",").map((c) => [Number(c.split(":")[0]), `#${c.split(":")[1]}`]));
    try {
      for (const [index, c] of viewer.page.slide.display.channels.entries()) {
        const color = want.get(index);
        if (c.visible === !!color && (!color || c.color === color)) continue;
        await run("image.set-channel", { index, pane: 0, visible: !!color, ...(color ? { color } : {}) });
      }
    } catch (e) {
      say(e);
    } finally {
      following = false;
    }
  }
  $effect(() => {
    if (!channelsNow || following) return;
    if (channelsOf !== route.slide) [channelsOf, opened, followed] = [route.slide, channelsNow, 0];
    const link = route.channels;
    if (link && route.visit !== followed) {
      followed = route.visit;
      if (/^(none|\d+:[0-9a-f]{6}(,\d+:[0-9a-f]{6})*)$/.test(link) && link !== channelsNow) return void untrack(() => showChannels(link));
    }
    replaceChannels(channelsNow === opened ? null : channelsNow);
  });

  // Which task the viewer is in: the tabs, and Compare whenever the viewer
  // shows a second pane.
  const now = $derived(scanOnly ? "look" : viewer.page?.mode === "compare" ? "compare" : ui.task);
  const cellsRead = $derived(s?.detections_read ?? null);
  const tool = $derived(s?.tool ?? "move");
  const drawing = $derived(tool !== "move" && !scanOnly);
  // Shapes pick what lies in them instead of being drawn.
  const selecting = $derived(!!s?.selecting && drawing && tool !== "points");
  const sel = $derived(selectedFeature());
  const details = $derived(!!sel && !scanOnly && now !== "compare");
  // One cell pressed on the slide: what was measured in it.
  const cellPicked = $derived(s?.cell != null && (s.cells_selected ?? 0) <= 1 && !scanOnly && !details && now !== "compare");
  const title = $derived(now === "look" && route.scan ? (both ? "On these images" : "On this scan") : TITLE[now]);

  // Side by side needs the width: the card folds, and comes back after.
  let folding = false;
  $effect(() => {
    if (both && !folding) {
      folding = untrack(() => ui.card) && "open";
      ui.card = false;
    } else if (!both && folding) {
      ui.card = folding === "open" || untrack(() => ui.card);
      folding = false;
    }
  });
  // Where each is on the canvas, [left, top, right, bottom].
  const parts = $derived(viewer.page?.parts ?? {});
  const flips = $derived(flip.kinds.length > 1);
  // A phone's tray: a task's, or the details of what was tapped. Those can be
  // put away with an annotation still selected (`ui.away`), to drag it.
  const inHand = $derived(ui.phone && details && !ui.sheet && ui.away === sel.id);
  const trayOpen = $derived(ui.phone && !drawing && !findings.drawing && (ui.sheet || (details && !inHand) || cellPicked));
  let trayTall = $state(0);
  $effect(() => {
    if (ui.away && ui.away !== selKey) ui.away = null;
  });
  // Where a finger last went down on the slide, [y, when].
  let tapped = null;
  const touched = (e) => (tapped = ui.phone && e.isPrimary && e.target.closest?.(".stage") ? [e.clientY - canvas.getBoundingClientRect().top, performance.now()] : null);
  // The details of what was tapped open over the lower part of the slide: what
  // they would cover goes to the middle of the part above them.
  $effect(() => {
    if (trayOpen && !ui.sheet) untrack(keepInSight);
  });
  function keepInSight() {
    const [y, when] = tapped ?? [], view = viewer.page?.place?.view;
    tapped = null;
    const floor = stage.h - cover.bottom;
    // With a scan on the canvas too, the slide has only a part of it.
    if (y === undefined || performance.now() - when > 3000 || !view || parts.series || y < floor - 40) return;
    const [cx, cy, zoom] = view;
    act("view.set", { center: [cx, cy + (y - (cover.top + floor) / 2) / zoom], zoom });
  }
  function putAway() {
    if (!ui.sheet) {
      if (details) ui.away = sel.id;
      else act("selection.clear");
    }
    ui.sheet = false;
  }

  // Messages keep off a phone's tray, whose buttons change things, and off
  // the slice's details, which the viewer writes in the
  // scan's lower left corner: beside them, or above them where that leaves
  // no room.
  const toastsAt = $derived.by(() => {
    const at = route.scan && !tour.guide && parts.details;
    // Above the bar that the tray is dragged by, too.
    const tray = trayOpen ? trayTall + 14 : 0;
    if (!at) return tray ? `bottom: ${tray}px` : null;
    const [, top, right, bottom] = at;
    if (tray) return `bottom: ${Math.max(tray, stage.h - top + 8)}px`;
    // Beside them there is the zoom's card in the other corner.
    if (ui.phone || stage.w - right < 520) return `bottom: ${stage.h - top + 8}px`;
    // And off "not for diagnosis", in the middle of the same line.
    return `left: ${right + 12}px; right: ${both ? 16 : 210}px; bottom: ${stage.h - bottom + 26}px; width: auto; max-width: none; transform: none`;
  });

  /// A phone shows Undo and Redo once there is something to take back.
  const undoes = $derived(ui.phone && !scanOnly && !missing && !!(s?.undo || s?.redo));

  // What a phone shows while its tray is shut, for a note begun once it is
  // open.
  $effect(() => {
    const at = viewer.page?.place, region = viewer.page?.slide?.in_view;
    if (!ui.sheet && at?.view && region) untrack(() => (ui.before = { slide: at.slide, view: [...at.view], region: [...region] }));
  });

  // Tell the canvas which part of it the floating cards cover, so fit and
  // zoom-to-annotation centre in the part you can see. Side by side, the
  // details card lies over the slide instead: making room for it would move
  // the scan from under the pointer that picked an outline there.
  const pad = $derived(
    // During a tour the canvas stops short of the cards above and below.
    tour.guide && !tour.folded
      ? { left: !ui.phone && ui.card ? 312 : 0, right: 0, top: ui.phone ? 8 : 64, bottom: 8 }
      : ui.phone
      // Undo takes a row of its own over slides side by side, where it would
      // lie on whose slide it is.
      ? { left: 0, right: 0, top: route.scan ? 114 : now === "compare" && undoes ? 124 : 60, bottom: ui.sheet ? (ui.tray.kept ?? stage.h * 0.47) : (flips ? 128 : 74) + (stepped() || inHand ? 58 : 0) }
      : { left: ui.card ? 312 : 0, right: details && !both ? 312 : 0, top: now === "annotate" || (route.scan && !ui.card) ? 118 : 64, bottom: ui.film ? 80 : 60 },
  );
  // What hides the slide now, also where the canvas doesn't make room for it.
  const cover = $derived(inHand || !(details || cellPicked) ? pad : ui.phone ? { ...pad, bottom: Math.max(pad.bottom, ui.tray.kept ?? stage.h * 0.47) } : { ...pad, right: 312 });
  $effect(() => {
    here.cover = { ...cover };
  });
  $effect(() => {
    const p = { ...pad };
    here.pad = p;
    if (viewer.status === "ready") run("view.insets", p).catch(() => {});
  });

  const lookingAt = $derived(JSON.stringify([viewer.page?.place?.view, viewer.page?.parts?.slide, pad]));
  $effect(() => {
    lookingAt;
    untrack(tellThem);
  });

  /// Whether a key goes into words being written, or to a dialog.
  const writing = (el) => !!el.closest?.("textarea, select, dialog, [contenteditable], input:not([type=range], [type=checkbox], [type=radio], [type=color], [type=button])");

  function key(e) {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      e.stopPropagation();
      ui.palette = !ui.palette;
      return;
    }
    if (e.key === "Escape" && slideMenu && !ui.palette && !e.target.closest?.("dialog")) {
      slideMenu = false;
      e.stopPropagation();
      e.preventDefault();
      return;
    }
    if (e.key === "Escape" && ui.hint && !ui.palette && !e.target.closest?.("input, select, textarea, dialog, [contenteditable]")) {
      e.preventDefault();
      e.stopPropagation();
      dismiss();
      return;
    }
    if (e.key === "Escape" && findings.drawing && !ui.palette) {
      e.preventDefault();
      e.stopPropagation();
      stopFinding();
      return;
    }
    // The canvas takes Esc itself. With the focus elsewhere, as on the button
    // that picked the tool, it still puts down the tool, then the selection.
    if (e.key === "Escape" && route.name === "viewer" && !ui.palette && e.target !== canvas && (drawing || s?.selected?.length || s?.cells_selected || s?.cell != null) && !e.target.closest?.("input, select, textarea, dialog, [contenteditable]")) {
      e.preventDefault();
      e.stopPropagation();
      act("edit.escape");
      return;
    }
    // The canvas takes undo itself. After a button or a tab the focus is on
    // that, and the same keys still take back the last change.
    if (missing) return;
    const undoes = { z: e.shiftKey ? "edit.redo" : "edit.undo", y: "edit.redo" }[e.key.toLowerCase()];
    if ((e.metaKey || e.ctrlKey) && !e.altKey && undoes && route.name === "viewer" && viewer.status === "ready" && !ui.palette && e.target !== canvas && !writing(e.target)) {
      e.preventDefault();
      e.stopPropagation();
      act(undoes);
      return;
    }
    // Delete too, as after choosing one in the list. A locked one is said to
    // be locked here, with a button to unlock it.
    if ((e.key === "Delete" || e.key === "Backspace") && !e.metaKey && !e.ctrlKey && !e.altKey && route.name === "viewer" && !scanOnly && !viewOnly() && !ui.palette && s?.selected?.length && !drawing && (e.target !== canvas || (sel && isLocked(sel))) && !writing(e.target)) {
      e.preventDefault();
      e.stopPropagation();
      if (!e.repeat) act("edit.delete");
      return;
    }
    // X: the patient's next kind of image. Backslash: side by side.
    if (e.metaKey || e.ctrlKey || e.altKey || e.repeat || route.name !== "viewer" || ui.palette || !flips) return;
    if (e.target.closest?.("input, select, textarea, dialog, [contenteditable]")) return;
    const does = { x: next, "\\": sideBySide }[e.key.toLowerCase()];
    if (!does) return;
    e.preventDefault();
    e.stopPropagation();
    does();
  }
  // The first scroll, drag or swipe over an image says what it does. A slide
  // on its own project's terms needs no telling: only beside scans is
  // there anything to mix up.
  function over(e) {
    const r = canvas.getBoundingClientRect();
    const [x, y] = [e.clientX - r.left, e.clientY - r.top];
    const p = parts.series;
    return p && x >= p[0] && x < p[2] && y >= p[1] && y < p[3] ? "scan" : "slide";
  }
  const notice = (e, gesture) => {
    const kind = over(e);
    if (kind === "scan" || images.scans.length) noticed(kind, gesture);
  };
  let from = null;
  const down = (e) => (from = e.isPrimary && e.button === 0 ? [e.clientX, e.clientY] : null);
  function move(e) {
    if (!from || !e.buttons || findings.drawing || Math.hypot(e.clientX - from[0], e.clientY - from[1]) < 12) return;
    from = null;
    if (!drawing) notice(e, e.pointerType === "touch" ? "swipe" : "drag");
  }
  // A slide dragged from the strip. Caught on the way down, as the canvas
  // keeps drops to itself.
  function drop(e) {
    const id = e.dataTransfer.getData(SLIDE);
    if (!id) return;
    e.preventDefault();
    e.stopPropagation();
    const r = canvas.getBoundingClientRect();
    dropped(id, e.clientX - r.left, e.clientY - r.top).catch(say);
  }
  const closeAcct = (e) => {
    if (!e.target.closest?.(".acct")) acctOpen = false;
    if (!e.target.closest?.(".where, .slidemenu")) slideMenu = false;
  };

  const slideNow = $derived(ui.slides.find((x) => String(x.id) === String(route.slide)));
  const sections = $derived([
    ...(mine.here ? [["find", "Findings", `${mine.list.length}`, null]] : []),
    ...(agentMarks.list.length ? [["agent", "Drawn by an agent", `${agentMarks.list.length}`, null]] : []),
    ...(checks?.length ? [["check", "Check the outlines", "", null]] : []),
    ...(storedMasks ? [["stored", "Outlines stored with the scan", "", null]] : []),
    ...(anatomy ? [["anatomy", "Outline anatomy", "", null]] : []),
    ...(features ? [["features", "Measure features", "", null]] : []),
    ...(published.length ? [["pub", "Published outlines", "", null]] : []),
    ...(route.scan ? [["scan", both ? `${flip.scan?.label ?? "Scan"} window` : "Window", viewer.page?.series?.preset ?? "", null]] : []),
    ...(scanOnly ? [] : slideSections()),
  ]);
  function slideSections() {
    const preds = s?.predictions ?? [];
    return [
      ["ann", "Annotations", drawnText(), "view.annotations"],
      ...(qcOutlines().length && !isBlind(slideChecks.list) ? [["qc", "Slide QC", "", "view.qc-outlines"]] : []),
      ...(hasCells() ? [["cells", areTiles() ? "Tiles" : "Cells", (s?.detections ?? 0).toLocaleString(), "view.detections"]] : []),
      ...(preds.length ? [["pred", "Predictions", `${preds.length}`, "view.predictions"]] : []),
      ["image", multichannel() ? "Channels" : "Colour", multichannel() ? `${(s?.display?.channels ?? []).filter((c) => c.visible).length} of ${(s?.display?.channels ?? []).length}${s?.display?.loading ? " · loading…" : ""}` : "", null],
    ];
  }
  // Compare: every slide on the canvas has its own controls.
  let folded = $state({});
  const sides = $derived.by(() => {
    const others = viewer.page?.panes ?? [];
    const main = { pane: 0, place: viewer.page?.main_place, name: viewer.page?.place?.slide_name, display: s?.display };
    return (s ? [main, ...others] : []).map((p) => {
      const ch = p.display?.channels ?? [];
      const what = ch.length ? "Channels" : "Colour";
      return {
        pane: p.pane,
        title: others.length ? `${p.place}: ${what.toLowerCase()}` : what,
        name: others.length ? p.name : "",
        count: ch.length ? `${ch.filter((c) => c.visible).length} of ${ch.length}${p.display.loading ? " · loading…" : ""}` : "",
      };
    });
  });
  const drawTip = $derived.by(() => {
    const d = findings.drawing;
    if (!d) return "";
    const label = d.on === "scan" ? flip.scan?.label ?? "scan" : flip.slide?.label ?? "slide";
    if (d.place) return d.click ? `${ui.phone ? "Tap" : "Click"} where the ${flip.patient?.slides.find((x) => x.key === d.place)?.label ?? ""} slide is from. Its box is the size of the slide` : "Drag a box where the slide is from";
    const what = findings.list.find((f) => f.id === d.id)?.name ?? "a new finding";
    return `${SHAPES.find((x) => x.id === findings.shape).name} on the ${label}: ${what}`;
  });
  const unreviewed = $derived(!scanOnly && s?.predictions_visible ? (s.predictions ?? []).filter((p) => p.visible !== false && !p.provenance?.reviewed && ["map", "points"].includes(p.kind)).map((p) => p.name).join(", ") : "");
  // Counting with points: what each class has so far.
  const drawClass = $derived(s?.draw_class ?? null);
  const tally = $derived(tool === "points" ? countsText(drawClass) : "");
  // How to end an outline made corner by corner, which nothing else says.
  const corners = $derived(s?.corners ?? 0);
  const howToEnd = $derived(tool !== "polygon" ? "Press Esc or pick Move to stop."
    : corners >= 3 ? "To finish, click the first corner, double-click or press Enter. Undo takes back a corner."
    : "Click each corner, or drag around it. Press Esc or pick Move to stop.");
  const chosen = $derived((s?.selected ?? []).join());
  $effect(() => {
    const ids = chosen ? chosen.split(",") : [];
    untrack(() => lockedPassed(ids));
  });
  const toolName = $derived({ rectangle: "Rectangle", ellipse: "Ellipse", polygon: "Polygon", brush: "Brush", points: "Points", line: "Line", polyline: "Polyline", wand: "Wand" }[tool] ?? tool);
  $effect(() => {
    const p = route.name === "viewer" && route.project;
    if (p) untrack(() => { if (hf.project !== p) loadAccount(p).catch(() => {}); });
  });
</script>

<svelte:window onpopstate={() => (slideMenu = acctOpen = false)} onkeydowncapture={(e) => (ownKey(e), key(e))} onclick={closeAcct} onpointerdowncapture={(e) => (ownMove(e), touched(e))} onwheelcapture={ownMove} />

{#snippet body()}
  {#if ["look", "annotate"].includes(now) && (viewer.status === "loading" || (still && opening))}
    <!-- Nothing is known of the image yet: not even that it has no annotations.
         Cells and Review are there at once: they say what is left today, and
         a note can be begun meanwhile. -->
    <div class="pad"><p class="empty" role="status">Loading what is on this {scanOnly ? "scan" : "slide"}…</p></div>
  {:else if now === "look"}
    {#if toDecide(slideNow)}<button class="tophi" onclick={() => setTask("review")}><PhiChip standing={slideNow.phi} />Patient information (PHI): why, and where to decide</button>{/if}
    {#each sections as [id, name, count, toggle] (id)}
      <div class="sec">
        <div class="sechead">
          <button class="fold" aria-expanded={open[id]} onclick={() => (open[id] = !open[id])}><Icon name={open[id] ? "down" : "right"} size={14} />{name}<small>{count}</small></button>
          {#if id === "agent"}<Eye on={agentMarks.visible} label="what an agent drew" flip={hideAgentMarks} />{:else if toggle}<Eye on={isOn(toggle)} label={id === "qc" ? "slide QC outlines" : name.toLowerCase()} flip={() => act(toggle)} />{/if}
        </div>
        {#if open[id]}{#if id === "find"}<Findings />{:else if id === "agent"}<AgentMarks />{:else if id === "pub"}<Outlines {published} asked={listed.asked} ask={askOutlines} done={() => ui.phone && (ui.sheet = false)} />{:else if id === "check"}{#each checks as c (c.run.id + c.unit)}<ScanCheck check={c} reload={readAnatomy} />{/each}{:else if id === "stored"}<Outlines done={() => ui.phone && (ui.sheet = false)} />{:else if id === "anatomy"}<Anatomy state={anatomy} reload={readAnatomy} />{:else if id === "features"}<Features state={features} reload={readFeatures} />{:else if id === "scan"}<Contrast />{:else if id === "ann"}<Annotations done={() => ui.phone && (ui.sheet = false)} />{:else if id === "qc"}<SlideQc />{:else if id === "cells"}<ColorBy done={() => ui.phone && (ui.sheet = false)} /><CellTypes /><Found />{:else if id === "pred"}<Predictions done={() => ui.phone && (ui.sheet = false)} />{:else}<Channels />{/if}{/if}
      </div>
    {/each}
  {:else}
    <div class="pad">
      {#if now === "annotate"}
        <Reading />
        {#if ui.phone}<Tools labels skipMove />{/if}
        <h3>New shapes are labelled</h3>
        <div class="chips" role="group" aria-label="Class for new shapes">
          <button aria-pressed={!drawClass} onclick={() => act("tools.class", { class: "" })}>No class</button>
          {#each ui.classes as c (c.name)}<button aria-pressed={drawClass === c.name} onclick={() => act("tools.class", { class: c.name })}><i class="dot" style:background={`rgb(${c.color.slice(0, 3).join(",")})`}></i>{c.name}</button>{/each}
        </div>
        <div class="sechead drawn"><h3>Drawn so far <small>{drawnText()}</small></h3><Eye on={isOn("view.annotations")} label="annotations" flip={() => act("view.annotations")} /></div>
        {#if countsText()}<p class="facts">Points: {countsText()}</p>{/if}
        <Annotations done={() => ui.phone && (ui.sheet = false)} />
        {#if qcOutlines().length && !isBlind(slideChecks.list)}<div class="sechead drawn"><h3>Slide QC</h3><Eye on={isOn("view.qc-outlines")} label="slide QC outlines" flip={() => act("view.qc-outlines")} /></div><SlideQc />{/if}
      {:else if now === "cells"}
        <Finding />
        {#if hasCells()}
          <ColorBy done={() => ui.phone && (ui.sheet = false)} />
          <CellTypes />
          <Found />
          <CellSets />
          {#if markers && !areTiles()}<Gating />{/if}
          <h3>Plot two measurements</h3>
          <Explore />
          {#if !areTiles()}<Spatial /><Neighbourhoods />{/if}
          <CellTable />
          <Classify />
          {#if canDetect()}
            <h3>Find more cells</h3>
            <Detect {stage} {cover} />
          {/if}
        {:else if s?.detections_loading || (!s && !canDetect())}
          <p class="empty" role="status">Loading the cells on this slide…</p>
          {#if cellsRead?.percent != null}<div class="opacity"><progress max="100" value={cellsRead.percent} aria-label="Cells loaded"></progress><span>{cellsRead.percent}%</span></div>
          {:else if cellsRead?.mb}<p class="facts">{cellsRead.mb} MB so far</p>{/if}
        {:else if !canDetect()}
          <p class="empty">No cells have been detected or outlined on this slide.</p>
          <CellSets />
        {:else}
          <p class="empty">No cells have been detected or outlined on this slide yet.{publicSite() ? "" : " Find them with a cell detector:"}</p>
          <Detect {stage} {cover} />
          <CellSets />
        {/if}
      {:else if now === "compare"}
        <Compare />
        {#each sides as p (p.pane)}
          <div class="sec side">
            <button class="fold" aria-expanded={!folded[p.pane]} onclick={() => (folded[p.pane] = !folded[p.pane])}><Icon name={folded[p.pane] ? "right" : "down"} size={14} />{p.title}<small>{p.count}</small></button>
            {#if p.name}<p class="facts of">{p.name}</p>{/if}
            {#if !folded[p.pane]}<Channels pane={p.pane} views={false} />{/if}
          </div>
        {/each}
      {:else}
        <Reading />
        <Review />
      {/if}
    </div>
  {/if}
{/snippet}

{#snippet taskTabs()}
  <nav class="float modes tasktabs" aria-label="Task">
    {#each tasks() as [id, n, icon]}<button aria-pressed={now === id} onclick={() => setTask(id)}><Icon name={icon} size={17} /><span>{n}</span></button>{/each}
  </nav>
{/snippet}

{#snippet slicePlace()}
  <div class="slicepos" role="status" aria-live="off">Slice {viewer.page.series.slice + 1} of {viewer.page.series.slices}{#if !viewer.page.series.done}<small>&nbsp;· {viewer.page.series.loaded} loaded</small>{/if}</div>
{/snippet}

<div class="vw" bind:this={root}>
  <div class={["app", "canvas", "both", { phone: ui.phone, flips, beside: both, touring: !!tour.guide && !tour.folded }]}>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="stage" inert={!!missing} bind:clientWidth={stage.w} bind:clientHeight={stage.h} onwheelcapture={(e) => (lift(), crossing(e)) || (!e.ctrlKey && notice(e, "scroll"))} ontouchstartcapture={touches} ontouchendcapture={touches} ontouchcancelcapture={touches} ontouchmovecapture={crossing} onpointerdowncapture={(e) => (lift(), down(e))} onpointermovecapture={move} ondragovercapture={(e) => e.dataTransfer.types.includes(SLIDE) && e.preventDefault()} ondropcapture={drop}>
      <canvas bind:this={canvas} onpointermove={mouse} onpointerleave={() => point(null)} id="patina" aria-label={scanOnly ? "Scan viewer" : both ? "Scan and slide viewer" : "Slide viewer"} tabindex="0"></canvas>
      {#if still && !missing && viewer.status !== "failed" && route.name === "viewer"}<Still {stage} {pad} bind:shown={previewed} />{/if}
    </div>
    <!-- The canvas says it too, by the scale; this is for a screen reader. -->
    {#if unreviewed}<p class="sr-only">Unreviewed model output is drawn on the slide: {unreviewed}</p>{/if}
    {#if route.slide && !opening && !missing}<AreaBox /><Pointers />{/if}
    {#if viewer.status === "loading"}
      <div class="loading" role="status"><span>{still && previewed ? "Preview. You can move and zoom once the viewer has loaded" : "Loading the viewer"}{loadedPart == null ? "…" : `: ${loadedPart}%`}</span></div>
    {:else if viewer.status === "failed"}
      <div class="loading error" role="alert">The viewer could not start: {viewer.error}</div>
    {:else if opening}
      <div class="busy" role="status">Opening {slideName || (scanOnly ? "scan" : "slide")}…</div>
    {:else if s?.still_loading && route.slide && !missing}
      <div class="busy" role="status">{s.still_loading}</div>
    {/if}
    {#if missing}
      <!-- Over the canvas, which may still hold the slide before. -->
      <section class="missing" role="alert">
        {#if missing === "scan"}
          <h1>{slideName ? `“${slideName}”` : "This scan"} can't be opened</h1>
          <p>Its images could not be loaded, so nothing is shown here.</p>
          <details><summary>Technical details</summary><p>{why}</p></details>
          <button class="button primary" onclick={() => again++}>Try again</button>
          {#if route.project}<a class="button" href={href.project(route.project)}>All images in {project?.name ?? "the project"}</a>{/if}
        {:else}
          <h1>{missing === "project" ? "This project isn't here" : "This slide isn't here"}</h1>
          <p>It may have been removed, or it isn't shared with you.</p>
        {/if}
        {#if missing === "project"}<AskAccess project={route.project} />{/if}
        {#if missing === "slide"}<a class="button primary" href={href.project(route.project)}>All slides in {project?.name ?? "the project"}</a>{/if}
        <a class={["button", { primary: missing === "project" }]} href={href.home()}>{home}</a>
      </section>
    {/if}
    <div class="toasts" style={toastsAt}>
    {#each ui.problems.slice(-3) as text (text)}
      <div class="toast ask problem" role="alert"><span>{#if elsewhere(text)}<b>About {elsewhere(text)}, not the image shown:</b>{" "}{/if}{text}</span>{#if ui.locked[text]}<button onclick={() => unlock(text)}>Unlock</button>{/if}<button class="shut" aria-label="Close message" title="Close" onclick={() => { closeProblem(text); canvas.focus({ preventScroll: true }); }}><Icon name="close" /></button></div>
    {/each}
    {#each messages().filter((m) => m.error).slice(-3) as m (m.id)}
      <div class="toast ask problem" role="alert"><span>{m.text}</span>{#if closed(route.project).length}<button onclick={() => (hf.asked = true)}>Get access…</button>{/if}<button class="shut" aria-label="Close message" title="Close" onclick={() => { closeMessage(m); canvas.focus({ preventScroll: true }); }}><Icon name="close" /></button></div>
    {/each}
    {#each messages().filter((m) => !m.error) as m (m.id)}
      <div class={["toast", { ask: m.undo }]} role="status"><span>{#if m.agent}<b class="ai">AI</b> <strong>{m.agent}</strong>{" "}{/if}{m.text}</span>{#if m.undo}<button title="Take this back" onclick={() => { closeMessage(m); act("edit.undo"); canvas.focus({ preventScroll: true }); }}>Undo</button>{/if}</div>
    {/each}
    {#if ui.notice}<div class="toast" role="status">{ui.notice}</div>{/if}
    {#if ui.hint && !opening}
      <div class="toast ask" role="status"><span>{ui.hint.text}</span><button onclick={() => choose(ui.hint.kind, ui.hint.gesture, ui.hint.other).catch(say)}>{WORD[ui.hint.other]} instead</button><button class="shut" aria-label="Close hint" title="Close (Esc)" onclick={() => { dismiss(); canvas.focus({ preventScroll: true }); }}><Icon name="close" /></button></div>
    {/if}
    </div>
    {#if s?.problem && !scanOnly && !opening}
      <section class="float problem" aria-label="Problem with this slide">
        <strong>Part of this slide can't be shown</strong>
        <p>{s.problem.advice}</p>
        <details><summary>Technical details</summary><p>{s.problem.detail}</p></details>
      </section>
    {/if}
    {#if paused && !scanOnly && !opening}
      <section class="float usage" aria-label="Close-ups paused">
        <p>{paused.overview ? "This slide shows its zoomed-out view only." : "This slide cannot be prepared right now."} This month's budget for preparing close-ups is spent; they are back on {new Date(paused.until).toLocaleDateString(undefined, { day: "numeric", month: "long", timeZone: "UTC" })}.</p>
        <button onclick={() => (paused = null)}>OK</button>
      </section>
    {:else if usage.notice && !tour.guide && !scanOnly && !ui.hint && !opening && !(ui.phone && ui.sheet)}
      <section class="float usage" aria-label="Privacy notice">
        <p>We count which areas of slides people look at, so those can load faster. We don't record who you are. <a href="/privacy/">Privacy and how to turn it off</a></p>
        <button onclick={closeNotice}>OK</button>
      </section>
    {/if}

    <div class="topbar">
    <header class="float where" style:max-width={ui.phone ? `calc(100% - ${beside + 32}px)` : null}>
      <a class="back" href={backTo} title={backLabel} aria-label={backLabel}><Icon name="left" size={20} /></a>
      <button class="slidename" aria-haspopup="menu" aria-expanded={slideMenu} title="Other images, and the way out" onclick={() => (slideMenu = !slideMenu)}>
        <span><small>{#if ui.phone && saysViewOnly()}View only ·{" "}{/if}{#if numbered}{numbered} ·{" "}{/if}{project?.name ?? (isGuide(route.project) ? "Guided tour" : route.project ? "Project" : "Scan")}</small><strong>{(numbered ? scanTitle(flip.scan, flip.patient?.name) : slideName) || (route.scan ? "Scan" : "Slide")}</strong></span><Icon name={slideMenu ? "up" : "down"} size={16} />
      </button>
    </header>
    {#if flips && !ui.phone}<div class="float flip" role="group" aria-label="Which image"><Flip /></div>{/if}
    {#if !ui.phone && tasks().length > 1}{@render taskTabs()}{/if}
    </div>
    <!-- In every task, at one place: a phone has it once there is something
         to take back, so that the slide keeps its room. -->
    {#if undoes}<div class="float undoes"><History /></div>{/if}
    <div class="float actions" bind:offsetWidth={beside}>
      {#if !ui.phone && !scanOnly}<History />{/if}
      <button class="find" aria-label="Find anything" title={`Find anything (${FIND_KEYS})`} onclick={() => (ui.palette = true)}><Icon name="search" />{#if !ui.phone}<span>Find anything</span><kbd>{FIND_KEYS}</kbd>{/if}</button>
      {#if route.slide && !missing}<Here most={ui.phone ? 1 : 3} />{/if}
      {#if session.me || publicSite()}
        <div class="acct">
          {#if session.me}
            <button aria-haspopup="menu" aria-expanded={acctOpen} aria-label="Account: {displayName()}" title={displayName()} onclick={() => (acctOpen = !acctOpen)}><span class="avatar" aria-hidden="true">{displayName().slice(0, 1).toUpperCase()}</span></button>
          {:else}
            <button aria-haspopup="menu" aria-expanded={acctOpen} aria-label="Menu" title="Menu" onclick={() => (acctOpen = !acctOpen)}><Icon name="menu" /></button>
          {/if}
          {#if acctOpen}
            <ul class="menu" role="menu">
              <li role="none"><a role="menuitem" href={href.home()}>{home}</a></li>
              {#if addable}<li role="none"><button role="menuitem" onclick={() => { acctOpen = false; adding = addable; }}>Add to my project</button></li>{/if}
              {#if signInUrl()}<li role="none"><a role="menuitem" href={signInUrl()}>Sign in</a></li>{/if}
              {#if catalogPage(route.project)}<li role="none"><a role="menuitem" href={href.catalog()}>Data catalog</a></li>{/if}
              {#if route.project && !isGuide(route.project)}<li role="none"><a role="menuitem" href={href.project(route.project)}>All slides in {project?.name ?? "the project"}</a></li>{/if}
              {#if project && sharingOn()}<li role="none"><button role="menuitem" onclick={() => { acctOpen = false; sharingNow = true; }}>Share…</button></li>{/if}
              <li role="none"><a role="menuitem" href={classicViewer()}>Classic web viewer</a></li>
              {#if session.me}<li role="none"><button role="menuitem" onclick={signOut}>Sign out</button></li>{/if}
              {#if publicSite()}<li role="none"><a role="menuitem" href="/">About Patina</a></li>{/if}
              {#if countsUsage}
                <li role="none"><a role="menuitem" href="/privacy/">Privacy</a></li>
                <li role="none"><a role="menuitem" href="/terms/">Terms of use</a></li>
              {/if}
            </ul>
          {/if}
        </div>
      {/if}
    </div>

    {#if slideMenu}
      <div class="float slidemenu" aria-label="Images and places">
        <nav class="out" aria-label="Go to">
          {#if publicSite()}<a href="/"><Icon name="left" size={16} />Patina's front page</a>{/if}
          <!-- The rail has these on a laptop. -->
          {#if ui.phone}{#each places().filter((p) => p.to && !p.now) as p (p.id)}<a href={p.to}><Icon name={p.icon} size={16} />{p.name}</a>{/each}
          {:else}<a href={href.home()}><Icon name="home" size={16} />{home}</a>{/if}
          {#if route.project && !isGuide(route.project)}<a href={href.project(route.project)}>All slides in {project?.name ?? "the project"}</a>{/if}
          {#if addable}<button onclick={() => { slideMenu = false; adding = addable; }}><Icon name="plus" size={16} />Add to my project</button>{/if}
        </nav>
        {#if ui.phone && saysViewOnly()}<ViewOnlyWhy />{/if}
        <h3>{images.scans.length ? "Scans and slides" : "Slides in this project"}</h3>
        <Slides compare done={() => (slideMenu = false)} />
      </div>
    {/if}
    {#if missing}
      <!-- Nothing is up that a card or a tool could be about. -->
    {:else if !ui.phone}
      {#if now === "annotate"}<div class="float subbar"><Tools /></div>{/if}
      {#if ui.card}
        <section class="float card left" aria-label={title}>
          <div class="head"><h2>{title}</h2>
            {#if now === "cells" && hasCells()}<Eye on={isOn("view.detections")} label={areTiles() ? "tiles" : "cells"} flip={() => act("view.detections")} />{/if}
            <button class="icon" aria-label="Fold this card" title="Fold" onclick={() => (ui.card = false)}><Icon name="left" /></button></div>
          {#key now}<div class="scroll">{@render body()}</div>{/key}
        </section>
      {:else}
        <button class="float unfold" onclick={() => (ui.card = true)}><Icon name="layers" />{title} {#if !route.scan}<small>{drawn().length} annotations{hasCells() ? (areTiles() ? ", tiles" : ", cells") : ""}</small>{/if}</button>
      {/if}
      {#if details}<section class="float card right" aria-label="Selected annotation"><div class="scroll pad"><Details close /></div></section>{/if}
      {#if cellPicked}<section class="float card right" aria-label="Selected"><div class="scroll pad"><CellCard /></div></section>{/if}
      {#if ui.film}
        <div class="float filmstrip" aria-label={images.scans.length ? "Scans and slides in this project" : "Slides in this project"}><Slides strip /><button class="icon" aria-label="Hide the {images.scans.length ? "images" : "slides"}" title="Hide" onclick={() => (ui.film = false)}><Icon name="down" /></button></div>
      {:else}
        <button class="float filmstrip shut" onclick={() => (ui.film = true)}><Icon name="up" size={14} />{images.scans.length ? "Images" : "Slides"}</button>
      {/if}
      {#if route.scan && viewer.page?.series && !viewer.page.series.opening}
        <div class="float corner scan" style:right={both && parts.series ? `${stage.w - parts.series[2] + 26}px` : null}>
          {@render slicePlace()}
          <Gestures kind="scan" />
          <Zoom kind="scan" />
        </div>
      {/if}
      {#if !scanOnly}
        <div class="float corner">
          {#if ui.map}<Overview width={140} {stage} />{/if}
          <Gestures kind="slide" />
          <div class="line"><Zoom /><button class="icon" aria-pressed={ui.map} aria-label="Overview map" title="Overview map" onclick={() => (ui.map = !ui.map)}><Icon name="map" /></button></div>
        </div>
      {/if}
      {#if findings.drawing}<div class="stage-tip" role="status">{drawTip}. Press Esc to stop.</div>
      {:else if selecting}<div class="stage-tip selecting"><span role="status">Selection mode: {toolName} selects what is inside it or crosses it, and draws nothing.</span><button onclick={() => act("tools.selection-mode")}>Draw instead</button></div>
      {:else if drawing}<div class="stage-tip" role="status">Drawing{both ? " on the slide" : ""}: {toolName}{drawClass && tool !== "line" ? `, labelled ${drawClass}` : ""}. {#if tally}<b>{tally}</b>.{" "}{/if}{howToEnd}</div>{/if}
    {:else}
      {#if route.scan}<div class="float swipe"><Gestures kind="scan" /></div>{/if}
      {#if flips && !ui.sheet && !drawing && !findings.drawing}<div class="float flip" role="group" aria-label="Which image"><Flip /></div>{/if}
      {#if !ui.sheet && !drawing && !findings.drawing && !details && !cellPicked}<TopTiles />{/if}
      {#if inHand && !drawing && !findings.drawing}<InHand />{/if}
      {#if trayOpen}
        <section bind:offsetHeight={trayTall} class={["sheet", "low", { short: now === "compare" || now === "review" }]} aria-label={ui.sheet ? title : "Selected"} style:max-height={ui.tray.tall === null ? null : `min(${ui.tray.tall}px, var(--most))`}>
          <Grab close={putAway} />
          <!-- Each task from its top. -->
          {#key ui.sheet && now}<div class="scroll">{#if ui.sheet}{@render body()}{:else}<div class="pad">{#if details}<Details />{:else}<CellCard />{/if}</div>{/if}</div>{/key}
        </section>
      {/if}
      <nav class="float dock" aria-label="Task">
        {#if findings.drawing}
          <button class="wide" onclick={stopFinding}><Icon name="close" />{drawTip}</button>
        {:else if selecting}
          <button class="wide" onclick={() => act("tools.move")}><Icon name="close" /><span>Stop: {toolName}<small>Selection mode: it selects, and draws nothing</small></span></button>
          <button class="wide other" onclick={() => act("tools.selection-mode")}>Draw instead</button>
        {:else if drawing}
          <button class="wide" onclick={() => act("tools.move")}><Icon name={tool === "polygon" && corners >= 3 ? "check" : "close"} /><span>{tool === "polygon" && corners >= 3 ? "Finish" : "Stop drawing"}: {toolName}{#if tool === "polygon"}<small>{corners >= 3 ? "Closes the outline and keeps it. Undo takes back a corner" : "Tap each corner, or draw around it"}</small>{:else if tally}<small>{#if drawClass}Now: {drawClass}.{" "}{/if}{tally}</small>{/if}</span></button>
        {:else}
          {#each tasks() as [id, n, icon]}
            <button aria-label={n} aria-pressed={now === id && ui.sheet} class={{ here: now === id }} onclick={() => setTask(id)}><Icon name={icon} />{#if id === "look" && !scanOnly && drawn().length}<em>{drawn().length}</em>{:else if id === "review" && toAnswer}<em>{toAnswer}</em>{/if}<span>{n}</span></button>
          {/each}
        {/if}
      </nav>
    {/if}
    <Tour />
    <WhichScan />
    {#if ui.palette}<Palette />{/if}
    {#if sharingNow && project}<Share {project} view onclose={() => (sharingNow = false)} />{/if}
    {#if adding}<AddTo slides={[{ image: adding, name: ui.slides.find((s) => s.key === String(route.slide))?.name ?? "Slide" }]} onclose={() => (adding = null)} />{/if}
  </div>
</div>
