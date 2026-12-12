// Patina in the browser: window.patina, WebMCP tools and the accessible
// DOM layer. The viewer itself is Rust (crates/patina-app/src/web.rs); this
// file only connects it to the page.
//
// window.patina
//   ready                 Promise, resolves once the viewer runs
//   instructions()        how an agent should use the tools
//   tools()               MCP tool list: name, title, description,
//                         inputSchema, annotations, command, menu
//   call(name, args)      run a tool: MCP tools/call result
//                         ({content, structuredContent?, isError?})
//   run(commandId, args)  run a registry command by id ("view.set"); the
//                         result value, or throws with the reason
//   state()               the viewer state (state.get)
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

  async function call(name, args = {}) {
    await ready;
    return parse(await bindings.patina_call(name, JSON.stringify(args ?? {})));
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

  const patina = {
    ready,
    instructions: () => (bindings ? bindings.patina_instructions() : ""),
    tools: () => (bindings ? parse(bindings.patina_tools()) : []),
    call,
    run: async (id, args = {}) => unwrap(await call(toolName(id), args)),
    state: async () => unwrap(await call("state_get", {})),
  };
  Object.defineProperty(window, "patina", { value: Object.freeze(patina) });

  // ---- WebMCP ----

  /// What a WebMCP execute() returns: text for text results; the MCP
  /// result object when it holds an image (screenshots).
  function forWebMcp(result) {
    const content = result.content || [];
    if (result.isError) throw new Error(content.map((c) => c.text || "").join("\n") || "failed");
    if (content.some((c) => c.type !== "text")) return result;
    return content.map((c) => c.text).join("\n");
  }

  /// Register every tool with the browser's model context, if it has one
  /// (document.modelContext; navigator.modelContext in older builds and
  /// polyfills). Without it nothing happens: window.patina still works.
  async function registerWebMcp(tools) {
    const mc = document.modelContext || navigator.modelContext;
    if (!mc || typeof mc.registerTool !== "function") return 0;
    const done = [];
    for (const t of tools) {
      const tool = {
        name: t.name,
        title: t.title || undefined,
        description: t.description,
        inputSchema: t.inputSchema,
        annotations: { readOnlyHint: !!(t.annotations && t.annotations.readOnlyHint) },
        execute: async (input) => forWebMcp(await call(t.name, input || {})),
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
    try {
      const r = await call(t.name, {});
      const text = (r.content || []).filter((c) => c.type === "text").map((c) => c.text).join(" ");
      status(r.isError ? `${t.title}: ${text}` : `${t.title}: done`);
    } catch (e) {
      status(`${t.title}: ${e.message || e}`);
    }
    refreshState();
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
    if (s.project) rows.push(["Project", `${s.project.name} (${s.project.slides} slides)`]);
    if (s.slide) {
      rows.push(["Slide", s.slide]);
      rows.push(["Size", `${s.width} × ${s.height} pixels`]);
      if (s.microns_per_pixel) rows.push(["Pixel size", `${s.microns_per_pixel} µm`]);
      if (s.visible_rect) rows.push(["Showing", `x ${Math.round(s.visible_rect[0])} to ${Math.round(s.visible_rect[2])}, y ${Math.round(s.visible_rect[1])} to ${Math.round(s.visible_rect[3])}`]);
      if (s.channels && s.channels.length) rows.push(["Channels shown", s.channels.filter((c) => c.visible).map((c) => c.name).join(", ") || "none"]);
      rows.push(["Tool", s.tool]);
      rows.push(["Annotations", `${s.annotations}${s.selected && s.selected.length ? `, ${s.selected.length} selected` : ""}`]);
      if (s.detections) rows.push(["Detections", String(s.detections)]);
      if (s.undo) rows.push(["Undo", s.undo]);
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

  // ---- start ----

  async function connect(b) {
    bindings = b;
    while (!bindings.patina_is_ready()) await new Promise((r) => setTimeout(r, 25));
    const loading = document.getElementById("patina-loading");
    if (loading) loading.hidden = true;
    const tools = patina.tools();
    resolveReady(patina);
    buildCommands(tools);
    refreshState();
    setInterval(refreshState, 3000);
    const n = await registerWebMcp(tools);
    if (n) console.info(`Patina: ${n} WebMCP tools registered`);
    window.dispatchEvent(new CustomEvent("patina-api-ready", { detail: { tools: tools.length, webmcp: n } }));
  }

  // Trunk's loader puts the wasm exports on window.wasmBindings and then
  // fires TrunkApplicationStarted.
  if (window.wasmBindings) connect(window.wasmBindings);
  else addEventListener("TrunkApplicationStarted", () => connect(window.wasmBindings), { once: true });
})();
