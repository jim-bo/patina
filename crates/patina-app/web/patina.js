// Patina in the browser: window.patina, WebMCP tools and the accessible
// DOM layer. The viewer itself is Rust (crates/patina-app/src/web.rs); this
// file only connects it to the page.
//
// window.patina
//   ready                 Promise, resolves once the viewer runs
//   instructions()        how an agent should use the tools
//   tools()               MCP tool list: name, title, description,
//                         inputSchema, annotations, command, menu; on a
//                         view-only site, only what a visitor can use
//   call(name, args)      run a tool: MCP tools/call result
//                         ({content, structuredContent?, isError?})
//   run(commandId, args)  run a registry command by id ("view.set"); the
//                         result value, or throws with the reason
//   state()               the viewer state (state.get)
//   page()                what is open, the mode, the tool, annotation
//                         and selection counts, and why each command
//                         cannot run now (cheap; no call to the viewer)
//
// `patina-change` fires on window whenever page() would answer
// differently, so a page drawing its own menus and panels (the HTML shell,
// web-shell/) re-reads only then.
//
// Shell mode: when the canvas carries data-shell="html", the page around
// it owns the address bar and the controls, so this file leaves both
// alone and only provides window.patina and WebMCP.
//
// The address bar follows the viewer: #project=ID&slide=ID&view=X,Y,ZOOM.
// Reloading, Back and Forward, and shared links come back to the same
// place (after signing in).
//
// Every call runs on the viewer's UI thread through the same queue as the
// desktop's `patina --mcp`, so it is undoable and recorded in the action
// log as an agent's. The page holds no credential: the server's session
// cookie is HttpOnly.
(() => {
  "use strict";

  let bindings = null;
  let resolveReady;
  const ready = new Promise((r) => (resolveReady = r));

  const parse = (text) => JSON.parse(text);

  /// The server or site behind the page; null when nothing answers.
  const site = fetch("/api/v1/server").then((r) => (r.ok ? r.json() : null)).catch(() => null);
  /// On a site with published slides (patina.bio): find.js, and whether
  /// the person can only look.
  let finder = null;
  let visiting = false;

  async function call(name, args = {}) {
    await ready;
    if (finder && name === finder.FIND.name) return answer(() => finder.findSlides(args ?? {}));
    if (finder && name === finder.OPEN.name) return openSlide(args ?? {});
    if (name === "screenshot" && args?.window === true && !args.region && shellMode()) return pageShot(args);
    return viewerCall(name, args);
  }

  async function viewerCall(name, args) {
    return parse(await bindings.patina_call(name, JSON.stringify(args ?? {})));
  }

  /// What `f` resolves to, as an MCP result.
  async function answer(f) {
    try {
      const v = await f();
      return { content: [{ type: "text", text: JSON.stringify(v) }], structuredContent: v };
    } catch (e) {
      return { content: [{ type: "text", text: String(e?.message || e) }], isError: true };
    }
  }

  /// open_slide: the viewer's own commands, one after the other, so the
  /// person is asked once and in the usual way (AI-4 in docs/design.md).
  async function openSlide({ project, slide, scan }) {
    const steps = [];
    let there;
    try {
      if (!slide === !scan) throw new Error("give project and slide, or scan, as find_slides lists them");
      if (scan) {
        const s = await finder.scan(scan);
        if (!s) throw new Error(`there is no scan ${scan} here; find_slides lists them`);
        steps.push(["series_open", s.open]);
        there = finder.link(s);
      } else {
        const now = pageState()?.place;
        project ??= now?.project;
        if (!project) throw new Error("say which project the slide is in, as find_slides lists it");
        if (now?.project !== project) steps.push(["server_open_project", { server: location.origin, project }]);
        steps.push(["project_open_slide", { slide: String(slide) }]);
        there = finder.link({ project, slide });
      }
    } catch (e) {
      return { content: [{ type: "text", text: e.message }], isError: true };
    }
    for (const [name, args] of steps) {
      const r = await viewerCall(name, args);
      if (r.isError || r.structuredContent?.moved === false) return r;
    }
    // The page around the canvas goes along with a slide by itself, but
    // knows a scan by its address.
    if (scan && shellMode()) location.hash = new URL(there).hash;
    const shown = scan ? () => pageState()?.series?.loaded > 0 : () => pageState()?.slide && String(pageState().place?.slide) === String(slide);
    for (let i = 0; i < 600 && !shown(); i++) await new Promise((r) => setTimeout(r, 50));
    if (!shown()) return { content: [{ type: "text", text: "It is still opening. Call state_get in a moment to see whether it is there." }], isError: true };
    // Published cells come after the slide: until they are in, everything
    // that counts them says 0.
    for (let i = 0; !scan && i < 300 && pageState()?.slide?.detections_loading; i++) await new Promise((r) => setTimeout(r, 50));
    const { place, series, slide: on } = pageState();
    return answer(() => ({
      opened: true,
      link: there,
      ...(scan ? { slices: series.slices, slice: series.slice } : { name: place.slide_name, annotations: on?.annotations, cells: on?.detections_loading ? "still loading; state_get says when detections_loading is over" : on?.detections }),
      next: scan
        ? "series_state describes it, series_slice and series_window change what is shown, screenshot with window: true shows it."
        : "state_get describes it, layers_list says what is drawn on it, screenshot shows it.",
    }));
  }

  function toolName(id) {
    return id.replace(/[.-]/g, "_");
  }

  /// The value of a call, or an Error with the reason.
  function unwrap(result) {
    const text = (result.content || []).filter((c) => c.type === "text").map((c) => c.text).join("\n");
    if (result.isError) throw new Error(text || "failed");
    if (result.structuredContent !== undefined) return result.structuredContent;
    try {
      return JSON.parse(text);
    } catch {
      return text;
    }
  }

  /// Every tool this build has, usable here or not.
  const allTools = () => (bindings ? parse(bindings.patina_tools()) : []);

  const patina = {
    ready,
    instructions: () => (!bindings ? "" : visiting ? finder.INSTRUCTIONS : bindings.patina_instructions()),
    tools: () => [...(finder ? [finder.FIND, finder.OPEN] : []), ...allTools().filter((t) => t.visitor || !visiting)],
    call,
    run: async (id, args = {}) => unwrap(await call(toolName(id), args)),
    /// Run command `id` as the person, for a page's own controls (the HTML
    /// shell): recorded as theirs, so it may do what only a person does,
    /// such as accepting an agent's finding. Agents use run.
    act: async (id, args = {}) => {
      await ready;
      return unwrap(parse(await bindings.patina_act(id, JSON.stringify(args ?? {}))));
    },
    state: async () => unwrap(await call("state_get", {})),
    page: () => pageState(),
  };
  Object.defineProperty(window, "patina", { value: Object.freeze(patina) });

  // ---- the whole page as a picture ----
  //
  // In shell mode the panels are HTML around the canvas, so the viewer's
  // own picture of its window holds only the slide. No browser lets a page
  // photograph itself without asking the person each time, so this draws
  // the page again: a copy of the document with its styles, every canvas
  // and image replaced by what it shows now, as an SVG image. Hover and
  // focus styles are not in it.

  async function pageShot(args) {
    const fail = (text) => ({ content: [{ type: "text", text }], isError: true });
    const W = innerWidth, H = innerHeight;
    const max = Math.min(4096, Math.max(64, Number(args.max_size) || 1568));
    const scale = Math.min(devicePixelRatio || 1, max / Math.max(W, H));
    const meta = { region: null, width: Math.round(W * scale), height: Math.round(H * scale), scale, settled: true, canvas: null };
    try {
      // The slide, once its tiles have loaded; not while Home covers it (a
      // hidden canvas draws no frames).
      const main = document.getElementById("patina");
      let slide = null;
      if (main?.checkVisibility() && main.clientWidth) {
        const r = await viewerCall("screenshot", { window: true, max_size: 4096 });
        if (r.isError) return r;
        const [img, text] = r.content;
        slide = `data:${img.mimeType};base64,${img.data}`;
        const m = JSON.parse(text.text);
        const box = main.getBoundingClientRect();
        meta.region = m.region;
        meta.settled = m.settled;
        meta.canvas = m.canvas?.map((v, i) => Math.round((v / m.scale + (i % 2 ? box.top : box.left)) * scale)) ?? null;
      }
      const svg = pageSvg(W, H, (el) => (el === main ? slide : null));
      const pic = new Image();
      pic.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
      await pic.decode();
      const out = document.createElement("canvas");
      out.width = meta.width;
      out.height = meta.height;
      out.getContext("2d").drawImage(pic, 0, 0, out.width, out.height);
      let url = out.toDataURL("image/png");
      if (url.length > 2 << 20) url = out.toDataURL("image/jpeg", 0.9);
      const [, mimeType, data] = url.match(/^data:([^;]+);base64,(.*)$/s);
      return { content: [{ type: "image", data, mimeType }, { type: "text", text: JSON.stringify(meta) }] };
    } catch (e) {
      return fail(`this browser could not draw the whole page (${e?.message || e}); screenshot without window shows the slide`);
    }
  }

  /// The document as it shows now, as the text of an SVG image. `picture`
  /// may give a canvas's contents as a data: URL.
  function pageSvg(W, H, picture) {
    const root = document.documentElement;
    const copy = root.cloneNode(true);
    const from = [root, ...root.querySelectorAll("*")];
    const to = [copy, ...copy.querySelectorAll("*")];
    const still = (el) => {
      const c = document.createElement("canvas");
      c.width = el.naturalWidth || el.width;
      c.height = el.naturalHeight || el.height;
      if (!c.width || !c.height) return "";
      c.getContext("2d").drawImage(el, 0, 0);
      return c.toDataURL();
    };
    const drop = [];
    from.forEach((el, i) => {
      const c = to[i];
      if (el.matches("script, link, style, noscript, iframe")) {
        drop.push(c);
      } else if (el instanceof HTMLCanvasElement) {
        const img = document.createElement("img");
        for (const a of el.attributes) if (a.name !== "width" && a.name !== "height") img.setAttribute(a.name, a.value);
        // An img does not stretch to inset: 0 as sized canvases do.
        img.style.width = `${el.offsetWidth}px`;
        img.style.height = `${el.offsetHeight}px`;
        const src = picture(el) ?? (el.checkVisibility() ? still(el) : "");
        if (src) img.src = src;
        c.replaceWith(img);
      } else if (el instanceof HTMLImageElement) {
        c.removeAttribute("srcset");
        c.removeAttribute("loading");
        if (el.complete && el.naturalWidth && el.checkVisibility()) c.setAttribute("src", still(el));
        else c.removeAttribute("src");
      } else if (el instanceof HTMLInputElement) {
        if (el.type !== "password" && el.type !== "file") c.setAttribute("value", el.value);
        c.toggleAttribute("checked", el.checked);
      } else if (el instanceof HTMLTextAreaElement) {
        c.textContent = el.value;
      } else if (el instanceof HTMLOptionElement) {
        c.toggleAttribute("selected", el.selected);
      }
      // A copy cannot be scrolled: move what is inside instead.
      if (el !== root && (el.scrollTop || el.scrollLeft)) {
        for (const k of c.children) k.style.translate = `${-el.scrollLeft}px ${-el.scrollTop}px`;
        c.style.overflow = "hidden";
      }
    });
    for (const c of drop) c.remove();
    if (scrollX || scrollY) copy.querySelector("body").style.translate = `${-scrollX}px ${-scrollY}px`;
    copy.style.cssText += `;display:block;width:${W}px;height:${H}px;overflow:hidden`;
    const style = document.createElement("style");
    for (const sheet of [...document.styleSheets, ...document.adoptedStyleSheets]) {
      try {
        // The SVG is the root of its own image, not <html>.
        for (const r of sheet.cssRules) style.append(r.cssText.replaceAll(":root", ":is(:root, html)"), "\n");
      } catch {
        // Another site's style sheet cannot be read.
      }
    }
    copy.querySelector("head").append(style);
    const xhtml = new XMLSerializer().serializeToString(copy);
    return `<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${H}"><foreignObject width="100%" height="100%">${xhtml}</foreignObject></svg>`;
  }

  // ---- WebMCP ----

  /// What a WebMCP execute() returns: text for text results; the MCP
  /// result object when it holds an image (screenshots). A failure is
  /// returned too, not thrown: Chrome tells the agent only "Tool execution
  /// failed." of what is thrown, and the reason is what it needs.
  function forWebMcp(result) {
    const content = result.content || [];
    if (result.isError) return `Failed: ${content.map((c) => c.text || "").join("\n") || "no reason given"}`;
    if (content.some((c) => c.type !== "text")) return result;
    return content.map((c) => c.text).join("\n");
  }

  /// Register the tools() with the browser's model context, if it has one
  /// (document.modelContext; navigator.modelContext in older builds and
  /// polyfills). Without it nothing happens: window.patina still works.
  async function registerWebMcp(tools) {
    const mc = document.modelContext || navigator.modelContext;
    if (!mc || typeof mc.registerTool !== "function") return 0;
    // Nobody can tell which AI the browser's agent is, so a server that
    // shows patient data only to AI it approved offers it nothing here.
    if (["approved", "off"].includes((await site)?.agents)) return 0;
    const done = [];
    for (const t of tools) {
      const tool = {
        name: t.name,
        title: t.title || undefined,
        description: t.description,
        inputSchema: t.inputSchema,
        annotations: { readOnlyHint: !!(t.annotations && t.annotations.readOnlyHint) },
        execute: async (input) =>
          forWebMcp(await call(t.name, input || {}).catch((e) => ({ isError: true, content: [{ type: "text", text: String(e?.message || e) }] }))),
      };
      try {
        done.push(Promise.resolve(mc.registerTool(tool)));
      } catch (e) {
        console.warn("WebMCP: could not register", t.name, e);
      }
    }
    if (typeof mc.waitForToolsUntil === "function") mc.waitForToolsUntil(Promise.allSettled(done));
    await Promise.allSettled(done);
    return done.length;
  }

  // ---- the accessible layer ----

  const status = (text) => {
    const el = document.getElementById("patina-status");
    if (el) el.textContent = text;
  };

  /// What the viewer publishes for the page (see web.rs patina_page_state).
  function pageState() {
    if (!bindings) return null;
    try {
      return JSON.parse(bindings.patina_page_state() || "null");
    } catch {
      return null;
    }
  }

  /// Why each command cannot run now (null when it can), and whether
  /// toggles are on, by command id.
  let commandStates = new Map();

  /// Grey out buttons that cannot run now, with the reason, and mark
  /// toggles pressed or not, as the desktop menus do. aria-disabled (not
  /// disabled) keeps them focusable, so the reason can be read.
  function applyCommandStates(page) {
    commandStates = new Map((page?.commands || []).map((c) => [c.id, c]));
    for (const b of document.querySelectorAll("#patina-commands button[data-command]")) {
      const c = commandStates.get(b.dataset.command);
      const reason = c?.reason || null;
      if (reason) {
        b.setAttribute("aria-disabled", "true");
        b.title = reason;
      } else {
        b.removeAttribute("aria-disabled");
        b.removeAttribute("title");
      }
      if (c && c.on !== null && c.on !== undefined) b.setAttribute("aria-pressed", String(c.on));
      else b.removeAttribute("aria-pressed");
    }
  }

  /// Commands as buttons, grouped by menu. Commands that need arguments
  /// are listed with their description; agents and scripts call them.
  function buildCommands(tools) {
    const nav = document.getElementById("patina-commands");
    if (!nav) return;
    nav.replaceChildren();
    const h = document.createElement("h2");
    h.textContent = "Commands";
    nav.append(h);
    const menus = new Map();
    for (const t of tools) {
      if (!t.command) continue;
      const m = t.menu || "Other";
      if (!menus.has(m)) menus.set(m, []);
      menus.get(m).push(t);
    }
    for (const [menu, list] of menus) {
      const d = document.createElement("details");
      const s = document.createElement("summary");
      s.textContent = menu;
      d.append(s);
      const ul = document.createElement("ul");
      for (const t of list) {
        const li = document.createElement("li");
        const required = (t.inputSchema && t.inputSchema.required) || [];
        if (required.length === 0) {
          const b = document.createElement("button");
          b.type = "button";
          b.textContent = t.title || t.command;
          b.dataset.command = t.command;
          b.setAttribute("aria-description", t.description || "");
          b.addEventListener("click", () => act(t));
          li.append(b);
        } else {
          li.textContent = `${t.title || t.command}: ${t.description || ""}`;
        }
        ul.append(li);
      }
      d.append(ul);
      nav.append(d);
    }
  }

  async function act(t) {
    const reason = commandStates.get(t.command)?.reason;
    if (reason) {
      status(`${t.title}: not available. ${humanReason(reason)}`);
      return;
    }
    try {
      const r = await call(t.name, {});
      const text = (r.content || []).filter((c) => c.type === "text").map((c) => c.text).join(" ");
      status(r.isError ? `${t.title}: ${text}` : `${t.title}: done`);
    } catch (e) {
      status(`${t.title}: ${e.message || e}`);
    }
    refreshState();
  }

  /// "Zoom in needs an open slide" reads "Open a slide first."
  function humanReason(r) {
    if (/needs an open slide/.test(r)) return "Open a slide first.";
    if (/needs an open project/.test(r)) return "Open a project first.";
    return r;
  }

  /// Numbers people read: 0.6499999761581421 becomes 0.65.
  const num = (v, digits = 3) => Number(Number(v).toPrecision(digits)).toLocaleString();

  function toolTitle(name) {
    const t = allTools().find((t) => t.command === `tools.${name}`);
    return t ? t.title || name : name;
  }

  /// How much of the slide is on screen, in words.
  function describeView(s) {
    const r = s.visible_rect;
    if (!r || !s.width || !s.height) return null;
    const x0 = Math.max(0, r[0]), y0 = Math.max(0, r[1]);
    const x1 = Math.min(s.width, r[2]), y1 = Math.min(s.height, r[3]);
    const shown = Math.max(0, x1 - x0) * Math.max(0, y1 - y0) / (s.width * s.height);
    if (shown >= 0.98) return "the whole slide";
    const cx = Math.round(((x0 + x1) / 2 / s.width) * 100);
    const cy = Math.round(((y0 + y1) / 2 / s.height) * 100);
    const pct = shown < 0.001 ? "under 0.1%" : `${num(shown * 100, 2)}%`;
    let text = `${pct} of the slide, centred ${cx}% across and ${cy}% down`;
    if (s.microns_per_pixel) {
      const w = (x1 - x0) * s.microns_per_pixel;
      text += w >= 1000 ? `, ${num(w / 1000)} mm wide` : `, ${num(w)} µm wide`;
    }
    return text;
  }

  /// A short description of what is open, as a definition list.
  async function refreshState() {
    const dl = document.getElementById("patina-state");
    if (!dl || document.hidden) return;
    let s;
    try {
      s = await patina.state();
    } catch {
      return;
    }
    const rows = [];
    if (s.project) rows.push(["Project", `${s.project.name} (${s.project.slides} ${s.project.slides === 1 ? "slide" : "slides"})`]);
    if (s.slide) {
      rows.push(["Slide", s.slide]);
      rows.push(["Size", `${Number(s.width).toLocaleString()} × ${Number(s.height).toLocaleString()} pixels`]);
      if (s.microns_per_pixel) rows.push(["Pixel size", `${num(s.microns_per_pixel)} µm`]);
      const view = describeView(s);
      if (view) rows.push(["Showing", view]);
      if (s.zoom) rows.push(["Zoom", `${num(s.zoom * 100)}% of full resolution`]);
      if (s.channels && s.channels.length) rows.push(["Channels shown", s.channels.filter((c) => c.visible).map((c) => c.name).join(", ") || "none"]);
      rows.push(["Tool", toolTitle(s.tool)]);
      const sel = s.selected && s.selected.length ? `, ${s.selected.length} selected` : "";
      rows.push(["Annotations", `${s.annotations}${sel}`]);
      if (s.detections) rows.push(["Detections", Number(s.detections).toLocaleString()]);
      if (s.undo) rows.push(["Undo", s.undo]);
    } else if (s.project) {
      rows.push(["Slide", "none open; pick one in the project browser"]);
    } else {
      rows.push(["Slide", "none open"]);
    }
    const frag = document.createDocumentFragment();
    for (const [k, v] of rows) {
      const dt = document.createElement("dt");
      dt.textContent = k;
      const dd = document.createElement("dd");
      dd.textContent = v;
      frag.append(dt, dd);
    }
    dl.replaceChildren(frag);
  }

  // ---- the address bar ----

  /// #project=ID&slide=ID&view=X,Y,ZOOM as an object.
  function parsePlace(hash) {
    const p = new URLSearchParams((hash || "").replace(/^#/, ""));
    if (p.has("sign-in")) return null;
    const view = (p.get("view") || "").split(",").map(Number);
    return {
      project: p.get("project"),
      slide: p.get("slide"),
      view: view.length === 3 && view.every(Number.isFinite) ? view : null,
    };
  }

  function placeHash(place) {
    if (!place?.project) return "";
    // Written by hand so the view's commas stay readable.
    let h = `#project=${encodeURIComponent(place.project)}`;
    if (place.slide && !place.browser) {
      h += `&slide=${encodeURIComponent(place.slide)}`;
      if (place.view) h += `&view=${place.view.map((v, i) => (i < 2 ? Math.round(v) : Number(v.toPrecision(4)))).join(",")}`;
    }
    return h;
  }

  let lastPlace = null;
  let restoring = false;

  /// Follow the viewer: a new project or slide is a new history entry, so
  /// Back returns to it; panning and zooming only update the current one.
  function trackPlace(place) {
    if (restoring || !place) return;
    // A link just pasted, which `hashchange` below has yet to hear of.
    if (signInLink()) return;
    const hash = placeHash(place);
    if (hash === (location.hash || "")) {
      lastPlace = place;
      return;
    }
    const moved = !lastPlace || lastPlace.project !== place.project || (lastPlace.browser ? null : lastPlace.slide) !== (place.browser ? null : place.slide);
    const url = hash || location.pathname;
    if (moved && lastPlace) history.pushState(null, "", url);
    else history.replaceState(null, "", url);
    lastPlace = place;
    document.title = place.slide_name && !place.browser ? `${place.slide_name} – Patina` : "Patina";
  }

  /// Resolves once a slide is open with a view, or after 30 s.
  async function slideShown() {
    for (let i = 0; i < 600; i++) {
      const p = pageState();
      if (p?.slide && p.place?.view) return;
      await new Promise((r) => setTimeout(r, 50));
    }
  }

  /// Go to a place from the address bar: open the project and slide and
  /// set the view, through the same commands an agent would use.
  async function goTo(want) {
    if (!want?.project) return;
    restoring = true;
    try {
      const now = pageState()?.place || {};
      if (now.project !== want.project) {
        await patina.act("server.open-project", { server: location.origin, project: want.project });
      }
      if (want.slide) {
        const cur = pageState()?.place || {};
        if (cur.slide !== want.slide || cur.browser) {
          await patina.act("project.open-slide", { slide: want.slide });
        }
        await call("wait", {});
        // Opening finishes in the background on the web (the project's
        // replies arrive by fetch), and a reload may find the slide already
        // on its way: set the view once it is drawn.
        await slideShown();
        // Unless something else (an agent, a click) has moved on meanwhile.
        const shown = pageState();
        if (want.view && shown?.slide && shown.place?.slide === want.slide) {
          await patina.act("view.set", { center: [want.view[0], want.view[1]], zoom: want.view[2] });
        }
      } else if (!(pageState()?.place || {}).browser) {
        await patina.act("project.browser");
      }
    } catch (e) {
      status(`Could not open the linked place: ${e.message || e}`);
    } finally {
      restoring = false;
      lastPlace = pageState()?.place || null;
    }
  }

  /// After sign-in, return to the place in the address bar.
  /// The address bar keeps the place until then, even if signing in by
  /// hand takes a while.
  async function restorePlace(want) {
    if (!want?.project) return;
    restoring = true;
    for (;;) {
      let servers = [];
      try {
        servers = await patina.run("server.list");
      } catch {}
      if (servers[0]?.signed_in) break;
      await new Promise((r) => setTimeout(r, 200));
    }
    await goTo(want);
  }

  addEventListener("popstate", () => {
    if (shellMode()) return;
    const want = parsePlace(location.hash);
    if (want?.project) goTo(want);
  });

  // A sign-in link pasted into an open tab changes only the fragment,
  // which does not reload the page; reload so the new code is used.
  const signInLink = () => location.hash.startsWith("#sign-in=");
  addEventListener("hashchange", () => {
    if (signInLink()) location.reload();
  });

  const shellMode = () => document.getElementById("patina")?.dataset.shell === "html";

  function watchPage() {
    if (shellMode()) return;
    const page = pageState();
    if (!page) return;
    applyCommandStates(page);
    trackPlace(page.place);
  }

  // The canvas keeps keyboard focus for its own shortcuts (Tab included),
  // so F6, the usual key for moving between parts of a page, moves
  // between the viewer and the accessible controls.
  addEventListener(
    "keydown",
    (e) => {
      if (e.key !== "F6") return;
      e.preventDefault();
      e.stopPropagation();
      const panel = document.getElementById("patina-a11y");
      const canvas = document.getElementById("patina");
      if (panel && panel.contains(document.activeElement)) canvas?.focus();
      else panel?.querySelector("summary, button, a, [tabindex]")?.focus();
    },
    { capture: true },
  );

  // ---- going away ----
  //
  // Changes are saved a second after they are made. A page that is closed or
  // loaded again before that sends them off as it goes; where that can't be
  // done the browser asks first. Out of sight no frame runs, and a phone may
  // throw the page away without a word, so there they are saved at once.

  let leaving = false;
  addEventListener("beforeunload", (e) => {
    if (bindings?.patina_may_leave && !bindings.patina_may_leave()) e.preventDefault();
  });
  addEventListener("pagehide", () => {
    leaving = true;
    bindings?.patina_leave?.();
  });
  addEventListener("pageshow", () => (leaving = false));
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden" && !leaving) bindings?.patina_save_now?.();
  });

  // ---- the viewer relay ----
  //
  // With "Let AI agents drive this tab" on (Settings), the tab joins the
  // server's viewer relay: a WebSocket to /api/v1/viewers/connect, signed
  // in with the session cookie, so an agent using the server's MCP
  // (patina-server), signed in as the same person, can call this tab's
  // tools. Calls run through patina.call, as WebMCP's do. The viewer asks
  // with a "patina-relay" event and hears back through
  // patina_relay_status.

  let relaySock = null;
  let relayWanted = false;
  let relayBackoff = 1000;

  function relayStatus(s) {
    try {
      bindings?.patina_relay_status(s);
    } catch {
      // Still starting.
    }
  }

  function relayConnect() {
    if (!relayWanted || relaySock) return;
    const scheme = location.protocol === "https:" ? "wss://" : "ws://";
    relayStatus("connecting");
    const ws = new WebSocket(`${scheme}${location.host}/api/v1/viewers/connect`);
    relaySock = ws;
    ws.onopen = () => {
      const tools = patina.tools().map(({ name, title, description, inputSchema, annotations }) => ({
        name,
        title,
        description,
        inputSchema,
        annotations,
      }));
      ws.send(
        JSON.stringify({
          type: "hello",
          name: `Patina in a browser tab (${document.title || location.host})`,
          kind: "web",
          version: "",
          server: location.origin,
          tools,
        }),
      );
    };
    ws.onmessage = async (ev) => {
      let m;
      try {
        m = JSON.parse(ev.data);
      } catch {
        return;
      }
      if (m.type === "welcome") {
        relayBackoff = 1000;
        relayStatus(`connected ${m.id}`);
      } else if (m.type === "call") {
        relayStatus(`busy ${Date.now()}`);
        let result;
        try {
          result = await call(m.tool, m.arguments || {});
        } catch (e) {
          result = { content: [{ type: "text", text: String(e?.message || e) }], isError: true };
        }
        if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ type: "result", id: m.id, result }));
      }
    };
    ws.onclose = (ev) => {
      if (relaySock !== ws) return;
      relaySock = null;
      if (relayWanted) {
        relayStatus(`retrying ${ev.reason || "the connection closed"}`);
        setTimeout(relayConnect, relayBackoff);
        relayBackoff = Math.min(relayBackoff * 2, 30000);
      } else {
        relayStatus("off");
      }
    };
  }

  addEventListener("patina-relay", (e) => {
    relayWanted = !!e.detail?.on;
    if (relayWanted) {
      relayConnect();
    } else if (relaySock) {
      const s = relaySock;
      relaySock = null;
      s.close();
      relayStatus("off");
    }
  });

  // ---- tile decoding off the main thread ----
  //
  // window.patinaDecodeImage(bytes, grey): a JPEG or PNG tile decoded by
  // the browser's own decoder in a worker, so a screenful of tiles
  // arriving at once never stalls panning or zooming. Resolves to
  // {width, height, mips}: for grey, one plane of width*height bytes (the
  // first colour channel); otherwise RGBA rows for the full size and each
  // half size down to 1x1 (box filter, as decode.rs's `half`). The viewer
  // falls back to decoding itself where workers or OffscreenCanvas are
  // missing.
  const decodeSource = `
    function half(src, w, h) {
      const nw = Math.max(1, w >> 1), nh = Math.max(1, h >> 1);
      const out = new Uint8Array(nw * nh * 4);
      let o = 0;
      for (let y = 0; y < nh; y++) {
        const y0 = Math.min(2 * y, h - 1) * w, y1 = Math.min(2 * y + 1, h - 1) * w;
        for (let x = 0; x < nw; x++) {
          const x0 = Math.min(2 * x, w - 1), x1 = Math.min(2 * x + 1, w - 1);
          const a = (y0 + x0) * 4, b = (y0 + x1) * 4, c = (y1 + x0) * 4, d = (y1 + x1) * 4;
          for (let k = 0; k < 4; k++) out[o++] = (src[a + k] + src[b + k] + src[c + k] + src[d + k] + 2) >> 2;
        }
      }
      return out;
    }
    onmessage = async (ev) => {
      const { id, bytes, grey } = ev.data;
      try {
        const bmp = await createImageBitmap(new Blob([bytes]), {
          colorSpaceConversion: "none",
          premultiplyAlpha: "none",
        });
        const w = bmp.width, h = bmp.height;
        const ctx = new OffscreenCanvas(w, h).getContext("2d", { willReadFrequently: true });
        ctx.drawImage(bmp, 0, 0);
        bmp.close();
        const rgba = new Uint8Array(ctx.getImageData(0, 0, w, h).data.buffer);
        let mips;
        if (grey) {
          const g = new Uint8Array(w * h);
          for (let i = 0; i < g.length; i++) g[i] = rgba[i * 4];
          mips = [g];
        } else {
          mips = [rgba];
          let cw = w, ch = h;
          while (cw > 1 || ch > 1) {
            mips.push(half(mips[mips.length - 1], cw, ch));
            cw = Math.max(1, cw >> 1);
            ch = Math.max(1, ch >> 1);
          }
        }
        postMessage({ id, width: w, height: h, mips }, mips.map((m) => m.buffer));
      } catch (e) {
        postMessage({ id, error: String(e) });
      }
    };
  `;
  const decoders = [];
  const decoding = new Map();
  let decodeSeq = 0;
  function decoder() {
    if (!decoders.length) {
      const n = Math.max(2, Math.min(4, (navigator.hardwareConcurrency || 4) - 1));
      const src = URL.createObjectURL(new Blob([decodeSource], { type: "text/javascript" }));
      for (let i = 0; i < n; i++) {
        const w = new Worker(src);
        w.busy = 0;
        w.onmessage = (ev) => {
          w.busy--;
          const p = decoding.get(ev.data.id);
          decoding.delete(ev.data.id);
          if (!p) return;
          if (ev.data.error) p.reject(new Error(ev.data.error));
          else p.resolve(ev.data);
        };
        decoders.push(w);
      }
    }
    return decoders.reduce((a, b) => (b.busy < a.busy ? b : a));
  }
  if (typeof Worker === "function" && typeof OffscreenCanvas === "function" && typeof createImageBitmap === "function") {
    window.patinaDecodeImage = (bytes, grey) =>
      new Promise((resolve, reject) => {
        const id = ++decodeSeq;
        decoding.set(id, { resolve, reject });
        const w = decoder();
        w.busy++;
        w.postMessage({ id, bytes, grey: !!grey }, [bytes.buffer]);
      });
  }

  // ---- start ----

  async function connect(b) {
    bindings = b;
    while (!bindings.patina_is_ready()) await new Promise((r) => setTimeout(r, 25));
    const loading = document.getElementById("patina-loading");
    if (loading) loading.hidden = true;
    const s = await site;
    if (s?.anonymous || s?.read_only || s?.public_site) {
      finder = await import("/app/find.js").catch(() => null);
      visiting = !!finder && !!(s.anonymous || s.read_only);
    }
    const tools = patina.tools();
    resolveReady(patina);
    buildCommands(allTools());
    const linked = shellMode() ? null : parsePlace(location.hash);
    if (linked?.project) restoring = true;
    watchPage();
    setInterval(watchPage, 250);
    refreshState();
    setInterval(refreshState, 3000);
    restorePlace(linked);
    const n = await registerWebMcp(tools);
    if (n) console.info(`Patina: ${n} WebMCP tools registered`);
    window.dispatchEvent(new CustomEvent("patina-api-ready", { detail: { tools: tools.length, webmcp: n } }));
  }

  // Trunk's loader puts the wasm exports on window.wasmBindings and then
  // fires TrunkApplicationStarted.
  if (window.wasmBindings) connect(window.wasmBindings);
  else addEventListener("TrunkApplicationStarted", () => connect(window.wasmBindings), { once: true });
})();
