<script>
  // The slide itself: pan, zoom, draw, select. One instance stays mounted
  // while layouts change around it, as the real wasm canvas would.
  import { onMount } from "svelte";
  import { m, cells, redraw, slide, slideOf, list, classColor, TYPES, add, select, inside, bounds, setMode, zoomBy, stopGlide, undo, redo, remove, fit, start, glide, say, TOOLS, hasCells } from "../lib/state.svelte.js";
  import { makeGL } from "../lib/gl.js";
  import Icon from "./Icon.svelte";
  let host, glc, ov, gl, queued = false;
  let draft = $state(null), busy = $state(0), failed = $state(false);

  const area = $derived(m.layout === "both" && m.mode === "compare" ? { x: m.phone ? 0 : m.pad.l, h: m.phone ? m.stage.h - m.pad.b : m.stage.h } : { x: 0, h: m.stage.h });
  const panes = () => {
    const { w, h } = m.stage, a = slide();
    if (m.mode !== "compare") return [{ s: a, v: m.view, box: [0, 0, w, h], clip: [0, 0, w, h], main: true }];
    const b = slideOf(m.other), linked = a.space === b.space, v2 = linked ? m.view : m.view2;
    if (m.compare === "curtain" && linked) {
      const c = w * m.curtain;
      return [{ s: a, v: m.view, box: [0, 0, w, h], clip: [0, 0, c, h], main: true }, { s: b, v: v2, box: [0, 0, w, h], clip: [c, 0, w - c, h], linked }];
    }
    // Centre each side in what the card or sheet leaves in view, and let the
    // picture run on underneath.
    const x = area.x, H = area.h, half = (w - x) / 2;
    if (m.phone) return [{ s: a, v: m.view, box: [0, 0, w, H / 2 - 1], clip: [0, 0, w, H / 2 - 1], main: true, tag: [14, H / 2] }, { s: b, v: v2, box: [0, H - h + H / 2 + 1, w, 2 * h - 1.5 * H], clip: [0, H / 2 + 1, w, h - H / 2 - 1], linked, tag: [14, H] }];
    return [{ s: a, v: m.view, box: [0, 0, 2 * x + half - 1, h], clip: [0, 0, x + half - 1, h], main: true, tag: [x + 14, h] }, { s: b, v: v2, box: [x + half + 1, 0, half - 1, h], clip: [x + half + 1, 0, half - 1, h], linked, tag: [x + half + 14, h] }];
  };

  function paint() {
    queued = false;
    if (!host || !m.stage.w) return;
    const d = Math.min(2, devicePixelRatio || 1), W = Math.round(m.stage.w * d), H = Math.round(m.stage.h * d);
    for (const c of [glc, ov]) if (c.width !== W || c.height !== H) { c.width = W; c.height = H; }
    const px = (b) => b.map((v) => Math.round(v * d));
    gl?.clear();
    const g = ov.getContext("2d"); g.setTransform(d, 0, 0, d, 0, 0); g.clearRect(0, 0, m.stage.w, m.stage.h);
    for (const p of panes()) { gl?.draw(p.s, p.v, px(p.box), px(p.clip), d, m.channels, m.adjust); overlay(g, p); }
  }
  const ask = () => { if (!queued) { queued = true; requestAnimationFrame(paint); } };
  redraw.fn = ask;

  function overlay(g, p) {
    const [bx, by, bw, bh] = p.box, { x, y, z } = p.v, cx = bx + bw / 2, cy = by + bh / 2;
    const sx = (v) => (v - x) * z + cx, sy = (v) => (v - y) * z + cy;
    g.save(); g.beginPath(); g.rect(...p.clip); g.clip();
    if (m.cellsOn && p.s.space === "crc33") drawCells(g, p, sx, sy, z);
    if (m.annOn) for (const a of m.ann[p.s.id] ?? []) region(g, a, sx, sy, p.main && a.id === m.selected, p.clip);
    if (m.mode === "compare") { g.font = "600 13px system-ui, sans-serif"; const t = g.measureText(p.s.name).width + 18, [u, v] = p.tag ?? [p.clip[0] + 14, m.stage.h], y0 = v - (m.phone ? (m.layout === "canvas" && v === m.stage.h ? 146 : 40) : m.layout === "both" ? 118 : m.layout === "canvas" ? 92 : 74); g.fillStyle = "#101213e6"; g.beginPath(); g.roundRect(u, y0, t, 26, 6); g.fill(); g.fillStyle = "#fff"; g.fillText(p.s.name, u + 9, y0 + 18); }
    if (p.main && draft) {
      g.strokeStyle = classColor(m.cls); g.lineWidth = 2; g.setLineDash([6, 4]); g.beginPath();
      draft.pts.forEach(([a, b], i) => (i ? g.lineTo(sx(a), sy(b)) : g.moveTo(sx(a), sy(b))));
      if (draft.at) g.lineTo(sx(draft.at[0]), sy(draft.at[1]));
      g.stroke(); g.setLineDash([]);
      if (draft.kind === "polygon") for (const [a, b] of draft.pts) { g.fillStyle = "#fff"; g.fillRect(sx(a) - 3, sy(b) - 3, 6, 6); }
    }
    g.restore();
  }
  function region(g, a, sx, sy, sel, clip) {
    const c = classColor(a.cls);
    g.beginPath(); a.pts.forEach(([u, v], i) => (i ? g.lineTo(sx(u), sy(v)) : g.moveTo(sx(u), sy(v))));
    if (a.pts.length === 1) { g.beginPath(); g.arc(sx(a.pts[0][0]), sy(a.pts[0][1]), 7, 0, 7); }
    g.closePath(); g.globalAlpha = sel ? 0 : m.fill; g.fillStyle = c; g.fill(); g.globalAlpha = 1;
    if (sel) { g.lineWidth = 5; g.strokeStyle = "#fff"; g.stroke(); }
    g.lineWidth = sel ? 2.5 : 2; g.strokeStyle = c; g.stroke();
    if (!m.names) return;
    const [x0, y0, x1] = bounds(a), w = sx(x1) - sx(x0);
    if (w < 46 && !sel) return;
    g.font = "600 12px system-ui, sans-serif"; const t = g.measureText(a.name).width + 14, left = sx(x0), right = sx(x1), tx = right < clip[0] || left > clip[0] + clip[2] ? (left + right) / 2 : Math.max(clip[0] + 4, Math.min(clip[0] + clip[2] - t - 4, (left + right) / 2 - t / 2)), ty = sy(y0) - 26;
    g.fillStyle = "#101213e0"; g.beginPath(); g.roundRect(tx, ty, t, 20, 5); g.fill(); g.fillStyle = "#fff"; g.fillText(a.name, tx + 7, ty + 14);
  }
  function drawCells(g, p, sx, sy, z) {
    const r = cells.region, [cx, cy, cw, chh] = p.clip, off = new Set(m.hiddenTypes), mask = cells.pickedMask;
    const inb = (a, b) => a > cx - 20 && a < cx + cw + 20 && b > cy - 20 && b < cy + chh + 20;
    const det = p.s.detail, inD = (a, b) => a >= det[0] && a < det[0] + det[2] && b >= det[1] && b < det[1] + det[3];
    const by = TYPES.map(() => []); let n = 0;
    if (r) for (let i = 0; i < r.n; i++) if (!off.has(r.type[i]) && inb(sx(r.pos[2 * i] + r.ox), sy(r.pos[2 * i + 1] + r.oy))) { by[r.type[i]].push(i); n++; }
    const outlines = z > 0.07 && n < 14000 && m.cellStyle !== "dot";
    if (outlines || (r && z > 0.05)) by.forEach((ids, t) => {
      for (const pass of mask ? [0, 1] : [1]) {
        g.beginPath();
        for (const i of ids) {
          if (mask && mask[i] !== pass) continue;
          const ox = sx(r.pos[2 * i] + r.ox), oy = sy(r.pos[2 * i + 1] + r.oy);
          if (!outlines) { const q = Math.max(1.2, 9 * z); g.moveTo(ox + q, oy); g.arc(ox, oy, q, 0, 6.3); continue; }
          let k = r.start[i] * 2; g.moveTo(ox + r.poly[k] * z, oy + r.poly[k + 1] * z);
          for (let j = 1; j < r.count[i]; j++) { k += 2; g.lineTo(ox + r.poly[k] * z, oy + r.poly[k + 1] * z); }
          g.closePath();
        }
        g.globalAlpha = mask && !pass ? 0.16 : 1; g.strokeStyle = g.fillStyle = TYPES[t].color; g.lineWidth = mask && pass ? 2 : 1.2;
        if (!outlines) g.fill(); else { if (m.cellStyle === "fill" || (mask && pass)) { const a = g.globalAlpha; g.globalAlpha = a * 0.55; g.fill(); g.globalAlpha = a; } g.stroke(); }
      }
    });
    const s = cells.slide, fine = r && z > 0.05, q = z > 0.03 ? 2.4 : 1.5;
    if (s) TYPES.forEach((T, t) => {
      if (off.has(t)) return; g.globalAlpha = mask ? 0.2 : 0.85; g.fillStyle = T.color;
      for (let i = 0; i < s.n; i++) if (s.type[i] === t) { const a = s.pos[2 * i], b = s.pos[2 * i + 1]; if (fine && inD(a, b)) continue; const u = sx(a), v = sy(b); if (inb(u, v)) g.fillRect(u - q / 2, v - q / 2, q, q); }
    });
    g.globalAlpha = 1;
  }

  // Repaint when anything drawn changes.
  $effect(() => {
    JSON.stringify([m.view, m.view2, m.stage, m.slide, m.other, m.mode, m.compare, m.curtain, area, m.layout, m.phone, m.channels.map((c) => [c.on, c.color, c.min, c.max]), m.adjust, m.annOn, m.names, m.fill,
      m.cellsOn, m.cellStyle, m.hiddenTypes, m.selected, m.cls, m.loading, m.picked, draft]);
    for (const a of list()) { a.cls; a.name; a.pts.length; }
    list().length; ask();
  });

  onMount(() => {
    gl = makeGL(glc, (n) => { busy = n; ask(); }); failed = !gl;
    let first = true;
    const size = new ResizeObserver(() => { m.stage = { w: host.clientWidth, h: host.clientHeight }; if (first && host.clientWidth) { first = false; m.view = start(); } });
    size.observe(host);
    host.addEventListener("wheel", wheel, { passive: false });
    return () => size.disconnect();
  });

  // Pointer positions in the app's own pixels, whatever the page scales it by.
  const at = (e) => { const r = host.getBoundingClientRect(), k = r.width / host.offsetWidth; return [(e.clientX - r.left) / k, (e.clientY - r.top) / k]; };
  const paneAt = (x, y) => panes().find((p) => x >= p.clip[0] && x <= p.clip[0] + p.clip[2] && y >= p.clip[1] && y <= p.clip[1] + p.clip[3]) ?? panes()[0];
  const toSlide = (p, x, y) => [p.v.x + (x - p.box[0] - p.box[2] / 2) / p.v.z, p.v.y + (y - p.box[1] - p.box[3] / 2) / p.v.z];
  const setView = (p, v) => { if (p.main || p.linked) m.view = v; else m.view2 = v; };
  function zoomAt(x, y, k) {
    const p = paneAt(x, y), [u, v] = toSlide(p, x, y), z = Math.min(2, Math.max(0.004, p.v.z * k));
    setView(p, { x: u - (x - p.box[0] - p.box[2] / 2) / z, y: v - (y - p.box[1] - p.box[3] / 2) / z, z });
  }
  function wheel(e) { e.preventDefault(); stopGlide(); const [x, y] = at(e); zoomAt(x, y, Math.exp(-Math.max(-120, Math.min(120, e.deltaY)) * (e.ctrlKey ? 0.012 : 0.0022))); }

  const pts = new Map(); let drag = null, pinch = null;
  function down(e) {
    if (e.target.closest("button, input")) return;
    stopGlide(); host.focus({ preventScroll: true }); host.setPointerCapture(e.pointerId);
    const [x, y] = at(e); pts.set(e.pointerId, [x, y]);
    if (pts.size === 2) { const [a, b] = [...pts.values()]; pinch = { d: Math.hypot(a[0] - b[0], a[1] - b[1]), c: [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2] }; drag = null; if (draft?.kind !== "polygon") draft = null; return; }
    const p = paneAt(x, y), q = toSlide(p, x, y);
    if (m.tool === "move" || !p.main) { drag = { x, y, v: { ...p.v }, p, moved: false }; return; }
    if (m.tool === "point") { add([q]); return; }
    if (m.tool === "polygon") {
      if (!draft) draft = { kind: "polygon", pts: [q], at: q };
      else { const f = draft.pts[0]; if (draft.pts.length > 2 && Math.hypot(f[0] - q[0], f[1] - q[1]) * p.v.z < 14) finish(); else draft.pts.push(q); }
      return;
    }
    draft = { kind: m.tool, a: q, pts: [q] };
  }
  function shape(a, b, kind) {
    if (kind === "rect") return [a, [b[0], a[1]], b, [a[0], b[1]]];
    const cx = (a[0] + b[0]) / 2, cy = (a[1] + b[1]) / 2, rx = Math.abs(a[0] - b[0]) / 2, ry = Math.abs(a[1] - b[1]) / 2;
    return Array.from({ length: 48 }, (_, i) => [cx + rx * Math.cos((i / 24) * Math.PI), cy + ry * Math.sin((i / 24) * Math.PI)]);
  }
  function move(e) {
    const [x, y] = at(e), p0 = paneAt(x, y); m.cursor = toSlide(p0, x, y);
    if (!pts.has(e.pointerId)) { if (draft?.kind === "polygon") draft.at = m.cursor; return; }
    pts.set(e.pointerId, [x, y]);
    if (pinch && pts.size === 2) {
      const [a, b] = [...pts.values()], d = Math.hypot(a[0] - b[0], a[1] - b[1]), c = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
      const p = paneAt(...pinch.c); setView(p, { ...p.v, x: p.v.x - (c[0] - pinch.c[0]) / p.v.z, y: p.v.y - (c[1] - pinch.c[1]) / p.v.z }); zoomAt(c[0], c[1], d / pinch.d); pinch = { d, c }; return;
    }
    if (drag) { if (Math.hypot(x - drag.x, y - drag.y) > 4) drag.moved = true; if (drag.moved) setView(drag.p, { x: drag.v.x - (x - drag.x) / drag.v.z, y: drag.v.y - (y - drag.y) / drag.v.z, z: drag.v.z }); return; }
    if (draft?.kind === "free") draft.pts.push(m.cursor);
    else if (draft?.a) { const s = shape(draft.a, m.cursor, draft.kind); draft.pts = [...s, s[0]]; }
  }
  function up(e) {
    pts.delete(e.pointerId); if (pinch) { if (!pts.size) pinch = null; return; }
    if (drag) {
      if (!drag.moved && drag.p.main && m.annOn) {
        const [u, v] = toSlide(drag.p, drag.x, drag.y), size = (a) => { const b = bounds(a); return (b[2] - b[0]) * (b[3] - b[1]); };
        const hit = list().filter((a) => (a.pts.length > 2 ? inside(a.pts, u, v) : Math.hypot(a.pts[0][0] - u, a.pts[0][1] - v) * m.view.z < 12)).sort((a, b) => size(a) - size(b))[0];
        m.selected = hit?.id ?? null;
      }
      drag = null; return;
    }
    if (draft && draft.kind !== "polygon") finish();
  }
  function finish() {
    const d = draft; draft = null; if (!d) return;
    let p = d.pts; if (d.kind !== "polygon" && d.kind !== "free") p = p.slice(0, -1);
    if (d.kind === "free") p = p.filter((_, i) => i % 3 === 0);
    if (p.length < 3) { m.tool = "move"; return say("That was a click. Drag on the slide to draw."); }
    const xs = p.map((q) => q[0]), ys = p.map((q) => q[1]);
    if ((Math.max(...xs) - Math.min(...xs)) * m.view.z < 5 && (Math.max(...ys) - Math.min(...ys)) * m.view.z < 5) return say("Drag on the slide to draw.");
    add(p.map((q) => q.map(Math.round)));
  }
  $effect(() => { m.tool; m.slide; draft = null; });

  function key(e) {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") { e.preventDefault(); m.palette = !m.palette; return; }
    if (e.key === "Escape") { if (draft) draft = null; else if (m.palette) m.palette = false; else if (m.tool !== "move") m.tool = "move"; else { m.selected = null; m.sheet = null; } return; }
    if (e.target.closest?.("input, textarea, select, [role=dialog]")) return;
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "z") { e.preventDefault(); e.shiftKey ? redo() : undo(); return; }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const t = TOOLS.find((t) => t.key.toLowerCase() === e.key.toLowerCase()); if (t) { m.tool = t.id; return; }
    if (e.key === "Enter" && draft && !e.target.closest?.("button")) finish();
    else if ((e.key === "Delete" || e.key === "Backspace") && m.selected) remove(m.selected);
    else if (e.key === "0") fit(); else if (e.key === "+" || e.key === "=") zoomBy(1.6); else if (e.key === "-") zoomBy(1 / 1.6);
    else if (e.key === "a") m.annOn = !m.annOn; else if (e.key === "c" && hasCells()) m.cellsOn = !m.cellsOn;
    else if (e.target === host && e.key.startsWith("Arrow")) { e.preventDefault(); const s = 80 / m.view.z; const [dx, dy] = { ArrowLeft: [-s, 0], ArrowRight: [s, 0], ArrowUp: [0, -s], ArrowDown: [0, s] }[e.key]; m.view = { ...m.view, x: m.view.x + dx, y: m.view.y + dy }; }
  }
  const soft = $derived.by(() => { const d = slide().detail, v = m.view; return m.mode !== "compare" && v.z > (slide().space === "cam" ? 0.05 : 0.1) && (v.x < d[0] || v.y < d[1] || v.x > d[0] + d[2] || v.y > d[1] + d[3]); });
  const bar = $derived.by(() => { const um = slide().um / m.view.z, t = um * 110, p = 10 ** Math.floor(Math.log10(t)), n = [5, 2, 1].find((k) => k * p <= t) * p; return { w: n / um, label: n >= 1000 ? `${n / 1000} mm` : `${n} µm` }; });
  function curtain(e) { const r = host.getBoundingClientRect(); const mv = (ev) => (m.curtain = Math.min(0.97, Math.max(0.03, (ev.clientX - r.left) / r.width))); const el = e.currentTarget; el.setPointerCapture(e.pointerId); el.onpointermove = mv; el.onpointerup = () => (el.onpointermove = null); }
</script>

<svelte:window onkeydown={key} />
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div class="stage" bind:this={host} tabindex="0" role="application" aria-label="Slide {slide().name}. Drag to move, scroll to zoom." style:background={slide().bg}
  style:cursor={m.tool === "move" ? "grab" : "crosshair"} onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up} ondblclick={() => draft?.kind === "polygon" ? finish() : null}>
  <canvas bind:this={glc}></canvas><canvas bind:this={ov}></canvas>
  {#if failed}<p class="stage-note">This browser has no WebGL, so the slide can't be drawn.</p>{/if}
  {#if m.mode === "compare"}
    {#if m.compare === "curtain" && slide().space === slideOf(m.other).space}
      <button class="curtain" style:left="{m.curtain * 100}%" aria-label="Drag to uncover the other slide" onpointerdown={curtain}
        onkeydown={(e) => { if (e.key === "ArrowLeft") m.curtain = Math.max(0.03, m.curtain - 0.03); if (e.key === "ArrowRight") m.curtain = Math.min(0.97, m.curtain + 0.03); }}><Icon name="handle" /></button>
    {:else if m.phone}<i class="split h" style:top="{area.h / 2}px"></i>{:else}<i class="split" style:left="{area.x + (m.stage.w - area.x) / 2}px"></i>{/if}
  {/if}
  <div class="scale" style:width="{bar.w}px">{bar.label}</div>
  {#if draft?.kind === "polygon" && draft.pts.length > 2}<button class="solid finish" onclick={finish}>Finish shape</button>
  {:else if soft}<button class="soft" onclick={() => glide(start())}>This mockup is only sharp in one area. Go there</button>{/if}
  {#if busy}<div class="busy" role="status">Loading picture…</div>{/if}
</div>
