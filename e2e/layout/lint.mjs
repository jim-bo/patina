// Layout checks for any HTML page (the server's pages, the Svelte shell,
// the viewer's frame): run `lintPage(page)` in Playwright and get back the
// problems a person would see at that window size.
//
//   error  overflow-x   the page scrolls sideways
//   error  clipped      text cut off by its box with no ellipsis
//   error  offscreen    text or a control past the left or right edge
//   error  overlap      two pieces of text drawn over each other
//   warn   small-target a control under 24 x 24 px on a touch screen
//   warn   ellipsis     text shortened with an ellipsis (fine, but listed)
//
// It reads the DOM, so it cannot see inside the wasm canvas: the viewer's
// own panels are checked with screenshots and window.patina instead.
// Mark an element `data-layout-ok` to leave it and its children out.

/// The in-page part. Kept free of closures over Node values so
/// page.evaluate can send it.
function lintInPage({ touch }) {
  const problems = [];
  const vw = document.documentElement.clientWidth;
  const vh = window.innerHeight;
  const skip = (el) => el.closest("[data-layout-ok]");
  // Hidden on purpose counts as not shown: display none, invisible, or
  // the visually-hidden pattern (a 1px box that clips, or parked off the
  // left or top edge) screen-reader text and skip links use.
  const shown = (el) => {
    for (let e = el; e && e !== document.documentElement; e = e.parentElement) {
      const s = getComputedStyle(e);
      if (s.display === "none" || s.visibility === "hidden" || Number(s.opacity) === 0) return false;
      if (s.overflow !== "visible" || s.clip !== "auto") {
        const r = e.getBoundingClientRect();
        if (r.width <= 1 || r.height <= 1) return false;
      }
    }
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && r.right > 0 && r.bottom > -window.scrollY;
  };
  const describe = (el) => {
    const id = el.id ? `#${el.id}` : "";
    const cls = typeof el.className === "string" && el.className.trim() ? "." + el.className.trim().split(/\s+/).slice(0, 2).join(".") : "";
    const text = (el.innerText || el.value || el.getAttribute("aria-label") || "").replace(/\s+/g, " ").trim().slice(0, 60);
    return `${el.tagName.toLowerCase()}${id}${cls}${text ? ` "${text}"` : ""}`;
  };
  const scrollsX = (el) => {
    for (let e = el.parentElement; e && e !== document.body; e = e.parentElement) {
      const o = getComputedStyle(e).overflowX;
      if ((o === "auto" || o === "scroll") && e.scrollWidth > e.clientWidth + 1) return true;
    }
    return false;
  };

  const doc = document.scrollingElement || document.documentElement;
  if (doc.scrollWidth > vw + 1) {
    // Name the widest culprits.
    const wide = [...document.body.querySelectorAll("*")]
      .filter((e) => !skip(e) && shown(e) && e.getBoundingClientRect().right > vw + 1 && !scrollsX(e))
      .sort((a, b) => b.getBoundingClientRect().right - a.getBoundingClientRect().right)
      .slice(0, 3)
      .map(describe);
    problems.push({ level: "error", kind: "overflow-x", what: `page is ${doc.scrollWidth}px wide in a ${vw}px window`, detail: wide.join("; ") });
  }

  // Every element that holds text of its own.
  const textEls = [];
  for (const el of document.body.querySelectorAll("*")) {
    if (["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "CANVAS", "SVG"].includes(el.tagName)) continue;
    const own = [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
    const field = (el.tagName === "INPUT" && !["hidden", "checkbox", "radio", "range", "color"].includes(el.type)) || el.tagName === "SELECT" || el.tagName === "TEXTAREA";
    if ((own || field) && !skip(el) && shown(el)) textEls.push(el);
  }

  for (const el of textEls) {
    const s = getComputedStyle(el);
    // The text's own extent: a long word or URL can run out of a box
    // that itself fits.
    const r = el.getBoundingClientRect();
    let right = r.right;
    for (const n of el.childNodes) {
      if (n.nodeType !== 3 || !n.textContent.trim()) continue;
      const range = document.createRange();
      range.selectNodeContents(n);
      right = Math.max(right, range.getBoundingClientRect().right);
    }
    if (s.position !== "fixed" && (right > vw + 1 || r.left < -1) && !scrollsX(el)) {
      problems.push({ level: "error", kind: "offscreen", what: describe(el), detail: `x ${Math.round(r.left)}..${Math.round(right)} in a ${vw}px window` });
      continue;
    }
    // Cut off by its own box, or by a parent that hides overflow.
    const field = ["INPUT", "SELECT", "TEXTAREA"].includes(el.tagName);
    if (!field && el.scrollWidth > el.clientWidth + 1 && s.overflowX !== "visible" && s.overflowX !== "auto" && s.overflowX !== "scroll") {
      // A line clamp ends in an ellipsis too, also inside one long word.
      if (s.textOverflow === "ellipsis" || s.webkitLineClamp !== "none") problems.push({ level: "warn", kind: "ellipsis", what: describe(el), detail: `${el.scrollWidth}px of text in ${el.clientWidth}px` });
      else problems.push({ level: "error", kind: "clipped", what: describe(el), detail: `${el.scrollWidth}px of text in ${el.clientWidth}px, no ellipsis` });
    }
    if (!field && el.scrollHeight > el.clientHeight + 2 && (s.overflowY === "hidden" || s.overflowY === "clip") && s.webkitLineClamp === "none") {
      problems.push({ level: "error", kind: "clipped", what: describe(el), detail: `${el.scrollHeight}px of text in ${el.clientHeight}px high box` });
    }
  }

  // Text over text: boxes of the text itself (Range rects), not of the
  // elements, so a label inside a card does not "overlap" the card.
  // Each is cut to what its scrolling or clipping boxes show: a name
  // scrolled out of a strip is not drawn over what lies beside the strip.
  const boxes = [];
  const cutTo = (el, r) => {
    let { left, top, right, bottom } = r;
    let need = null; // out of the flow: only a positioned box clips it
    for (let e = el; e && e !== document.body && e !== document.documentElement; e = e.parentElement) {
      const s = getComputedStyle(e);
      const placed = s.position !== "static" || s.transform !== "none";
      if ((!need || placed) && s.display !== "inline") {
        const b = e.getBoundingClientRect();
        if (s.overflowX !== "visible") [left, right] = [Math.max(left, b.left), Math.min(right, b.right)];
        if (s.overflowY !== "visible") [top, bottom] = [Math.max(top, b.top), Math.min(bottom, b.bottom)];
      }
      if (placed) need = null;
      if (s.position === "fixed") break;
      if (s.position === "absolute") need = "positioned";
    }
    return { left, top, right, bottom, width: right - left, height: bottom - top };
  };
  const add = (el, whole) => {
    const r = cutTo(el, whole);
    if (r.width > 1 && r.height > 1) boxes.push({ el, r });
  };
  for (const el of textEls) {
    if (["INPUT", "SELECT", "TEXTAREA"].includes(el.tagName)) {
      add(el, el.getBoundingClientRect());
      continue;
    }
    for (const n of el.childNodes) {
      if (n.nodeType !== 3 || !n.textContent.trim()) continue;
      const range = document.createRange();
      range.selectNodeContents(n);
      // Lines past a line clamp are laid out but not drawn.
      const own = el.getBoundingClientRect();
      const cut = getComputedStyle(el).webkitLineClamp !== "none" ? own.bottom - 2 : Infinity;
      for (const r of range.getClientRects()) if (r.top < cut) add(el, r);
    }
  }
  const seen = new Set();
  const cell = 64;
  const grid = new Map();
  boxes.forEach((b, i) => {
    for (let gx = Math.floor(b.r.left / cell); gx <= Math.floor(b.r.right / cell); gx++)
      for (let gy = Math.floor(b.r.top / cell); gy <= Math.floor(b.r.bottom / cell); gy++) {
        const k = `${gx},${gy}`;
        if (!grid.has(k)) grid.set(k, []);
        grid.get(k).push(i);
      }
  });
  for (const list of grid.values()) {
    for (let a = 0; a < list.length; a++)
      for (let b = a + 1; b < list.length; b++) {
        const A = boxes[list[a]];
        const B = boxes[list[b]];
        if (A.el === B.el || A.el.contains(B.el) || B.el.contains(A.el)) continue;
        const w = Math.min(A.r.right, B.r.right) - Math.max(A.r.left, B.r.left);
        const h = Math.min(A.r.bottom, B.r.bottom) - Math.max(A.r.top, B.r.top);
        // Line boxes of neighbouring lines touch by a pixel or two.
        if (w < 3 || h < Math.min(A.r.height, B.r.height) * 0.3) continue;
        // Only what is on screen: one of them must be the top element there.
        const cx = Math.max(A.r.left, B.r.left) + w / 2;
        const cy = Math.max(A.r.top, B.r.top) + h / 2;
        if (cx < 0 || cy < 0 || cx > vw || cy > vh * 4) continue;
        const key = [describe(A.el), describe(B.el)].sort().join(" | ");
        if (seen.has(key)) continue;
        seen.add(key);
        problems.push({ level: "error", kind: "overlap", what: `${describe(A.el)} over ${describe(B.el)}`, detail: `${Math.round(w)}x${Math.round(h)}px at ${Math.round(cx)},${Math.round(cy)}` });
      }
  }

  if (touch) {
    for (const el of document.body.querySelectorAll("a[href], button, input, select, summary, [role=button], [tabindex='0']")) {
      if (skip(el) || !shown(el) || el.type === "hidden") continue;
      const r = el.getBoundingClientRect();
      // Inline links inside running text are exempt, as in WCAG 2.5.8.
      if (el.tagName === "A" && getComputedStyle(el).display === "inline" && el.parentElement && /P|LI|SPAN/.test(el.parentElement.tagName)) continue;
      if (r.width < 24 || r.height < 24) problems.push({ level: "warn", kind: "small-target", what: describe(el), detail: `${Math.round(r.width)}x${Math.round(r.height)}px` });
    }
  }
  return problems;
}

/// Problems on `page` as it is now. `touch` adds the tap-target check.
export async function lintPage(page, { touch = false } = {}) {
  return page.evaluate(lintInPage, { touch });
}

/// A self-test: a page with each problem on purpose, and one with none.
/// `node e2e/layout/lint.mjs` runs it (seconds, no Patina build needed).
async function selfTest() {
  const { createRequire } = await import("node:module");
  const { chromium } = createRequire(import.meta.url)("playwright");
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 400, height: 600 } });
  const bad = `<!doctype html><body style="margin:0;font:16px sans-serif">
    <div style="width:120px;overflow:hidden;white-space:nowrap" id="cut">A project name far too long for its card</div>
    <div style="width:120px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis" id="dots">Another very long project name</div>
    <div style="position:relative;height:40px"><span style="position:absolute;left:0">Slide name</span><span style="position:absolute;left:20px">Overlapping</span></div>
    <div style="width:600px" id="wide">Too wide for a phone</div>
    <button style="width:16px;height:16px;padding:0">x</button>
  </body>`;
  await page.setContent(bad);
  const found = await lintPage(page, { touch: true });
  const kinds = new Set(found.map((p) => p.kind));
  const want = ["clipped", "ellipsis", "overlap", "overflow-x", "offscreen", "small-target"];
  const missing = want.filter((k) => !kinds.has(k));
  // A strip that scrolls: what it hides is over nothing, what it shows is.
  const strip = (left) => `<!doctype html><body style="margin:0;font:16px sans-serif"><div style="position:relative;height:40px">
    <div style="width:150px;overflow-x:auto;white-space:nowrap"><span>A slide name that runs on and on past the strip</span></div>
    <span style="position:absolute;top:0;left:${left}px">0.5×</span></div></body>`;
  const overlaps = async (left) => {
    await page.setContent(strip(left));
    return (await lintPage(page)).filter((p) => p.kind === "overlap").length;
  };
  if ((await overlaps(200)) !== 0) missing.push("text scrolled out of sight counts as an overlap");
  if ((await overlaps(60)) !== 1) missing.push("an overlap inside a scrolling strip");
  await page.setContent(`<!doctype html><body style="font:16px sans-serif"><h1>Projects</h1><p>Fine text that wraps as it should in a narrow window, with <a href="#">a link</a>.</p><button style="padding:12px">OK</button></body>`);
  const clean = await lintPage(page, { touch: true });
  await browser.close();
  if (missing.length || clean.length) {
    console.error("missed:", missing, "\nfalse alarms:", clean);
    process.exit(1);
  }
  console.log(`lint self-test passed: found ${[...kinds].join(", ")}; clean page clean`);
}

if (import.meta.url === `file://${process.argv[1]}`) await selfTest();
