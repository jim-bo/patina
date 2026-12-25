// Quick look: a small pan-and-zoom slide viewer for phones and for the
// front page, with no dependencies. It reads the view-only site's API:
//   GET /api/v1/images/{id}/info                    levels and tile size
//   GET /api/v1/images/{id}/tiles/{level}/{col}/{row}
// Level 0 is full resolution. Tiles that are not on the site (404) are
// drawn from a coarser level instead, so a snapshot with only its coarsest
// levels rendered still works. The full viewer is /app/.
//
// Multiplex slides come as raw intensity planes
// (application/x-patina-channels, see crates/patina-core/src/wire.rs). The
// quick look asks for up to four channels (nuclei blue, then epithelium,
// immune cells and stroma, picked by name), scales each between levels
// found in the coarsest tile, and adds their colours.

/** The image id in a slide record's `uri` (`/api/v1/images/<id>`). */
export function imageId(uri) {
  const m = /\/api\/v1\/images\/([0-9a-f]{20})(?:$|[/?#])/.exec(uri ?? "");
  return m ? m[1] : null;
}

/** Whether a slide's info describes an RGB brightfield image. */
export function isRgb(info) {
  // serde's form: "Rgb", or {"Multi": {...}}. Older info has no field.
  const c = info?.channels;
  return c === undefined || c === null || c === "Rgb";
}

/** The level to draw at `scale` (screen pixels per level-0 pixel, device
 * pixels included): the coarsest level still at least as sharp as the
 * screen. */
export function pickLevel(levels, scale) {
  const want = 1 / scale;
  let best = 0;
  levels.forEach((l, i) => {
    if (l.downsample <= want * 1.0001) best = i;
  });
  return best;
}

/** The tiles of `level` that cover a view: `view` is {x, y, w, h} in
 * level-0 pixels. */
export function visibleTiles(info, level, view) {
  const l = info.levels[level];
  const ts = info.tile_size;
  const d = l.downsample;
  const across = Math.ceil(l.width / ts);
  const down = Math.ceil(l.height / ts);
  const c0 = Math.max(0, Math.floor(view.x / d / ts));
  const r0 = Math.max(0, Math.floor(view.y / d / ts));
  const c1 = Math.min(across - 1, Math.floor((view.x + view.w) / d / ts));
  const r1 = Math.min(down - 1, Math.floor((view.y + view.h) / d / ts));
  const out = [];
  for (let r = r0; r <= r1; r++) for (let c = c0; c <= c1; c++) out.push([c, r]);
  return out;
}

/** A length for a scale bar about `target` screen pixels long, in microns,
 * rounded to 1, 2 or 5 times a power of ten. */
export function scaleBar(micronsPerScreenPx, target = 90) {
  const raw = micronsPerScreenPx * target;
  const p = 10 ** Math.floor(Math.log10(raw));
  const n = [5, 2, 1].map((k) => k * p).find((v) => v <= raw) ?? p;
  return { microns: n, px: n / micronsPerScreenPx, label: n >= 1000 ? `${n / 1000} mm` : `${n} µm` };
}

/** The centre of the tissue in an RGBA thumbnail: the mean position of
 * pixels clearly darker or more coloured than the glass. */
export function tissueCentre(rgba, w, h) {
  let sx = 0;
  let sy = 0;
  let n = 0;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const i = (y * w + x) * 4;
      const [r, g, b, a] = [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
      if (a < 128) continue;
      const sat = Math.max(r, g, b) - Math.min(r, g, b);
      if (sat > 30 && (r + g + b) / 3 < 235) {
        sx += x;
        sy += y;
        n++;
      }
    }
  }
  return n ? [sx / n, sy / n] : null;
}

/** A multichannel tile from its wire form: `PCH1`, a pixel type byte (0 u8,
 * 1 u16, 2 u32, 3 f32), width, height and channel count (u32 LE), the
 * channel indices, then the planes. */
export function decodeChannels(buf) {
  const v = new DataView(buf);
  const magic = String.fromCharCode(v.getUint8(0), v.getUint8(1), v.getUint8(2), v.getUint8(3));
  if (buf.byteLength < 17 || magic !== "PCH1") throw new Error("not a channel tile");
  const type = v.getUint8(4);
  const [w, h, n] = [v.getUint32(5, true), v.getUint32(9, true), v.getUint32(13, true)];
  const channels = [];
  let at = 17;
  for (let i = 0; i < n; i++, at += 4) channels.push(v.getUint32(at, true));
  const bytes = [1, 2, 4, 4][type];
  const Kind = [Uint8Array, Uint16Array, Uint32Array, Float32Array][type];
  if (!Kind) throw new Error("unknown pixel type");
  const size = w * h * bytes;
  if (buf.byteLength !== at + size * n) throw new Error("wrong length");
  // Copy each plane so it is aligned for its typed array.
  const planes = channels.map((_, i) => new Kind(buf.slice(at + i * size, at + (i + 1) * size)));
  return { width: w, height: h, channels, planes };
}

const MARKERS = [
  [/hoechst|dapi|dna|nucl/i, [40, 110, 255]],
  [/pan-?ck|keratin|e-?cad/i, [40, 230, 90]],
  [/cd45(?!ro)|ptprc/i, [255, 40, 200]],
  [/sma|actin|cd31|vim/i, [255, 150, 30]],
];

/** Up to four channels to show and their colours: a nuclear stain, then
 * epithelium, immune cells and stroma when the names say which; the first
 * channels otherwise. */
export function pickChannels(names) {
  const out = [];
  for (const [re, color] of MARKERS) {
    const i = names.findIndex((n, k) => re.test(n) && !out.some((o) => o.index === k));
    if (i >= 0) out.push({ index: i, color });
  }
  for (let i = 0; out.length < Math.min(3, names.length); i++) {
    if (!out.some((o) => o.index === i)) out.push({ index: i, color: MARKERS[out.length][1] });
  }
  return out;
}

/** The levels at the `lo` and `hi` fractions of a plane's values (zeros,
 * the padding outside the image, left out). */
export function channelRange(plane, lo = 0.5, hi = 0.998) {
  const v = Float64Array.from(plane).filter((x) => x > 0).sort();
  if (!v.length) return [0, 1];
  const at = (f) => v[Math.min(v.length - 1, Math.floor(f * v.length))];
  const a = at(lo);
  return [a, Math.max(a + 1e-6, at(hi))];
}

/** RGBA pixels from a decoded tile: each picked channel scaled to its
 * range and added in its colour. */
export function composite(tile, picks, ranges) {
  const n = tile.width * tile.height;
  const sum = new Float32Array(n * 3);
  picks.forEach((p, k) => {
    const at = tile.channels.indexOf(p.index);
    if (at < 0) return;
    const plane = tile.planes[at];
    const [a, b] = ranges[k];
    const span = b - a;
    for (let i = 0; i < n; i++) {
      const t = Math.min(1, Math.max(0, (plane[i] - a) / span));
      if (!t) continue;
      sum[i * 3] += t * p.color[0];
      sum[i * 3 + 1] += t * p.color[1];
      sum[i * 3 + 2] += t * p.color[2];
    }
  });
  const rgba = new Uint8ClampedArray(n * 4);
  for (let i = 0; i < n; i++) {
    rgba[i * 4] = sum[i * 3];
    rgba[i * 4 + 1] = sum[i * 3 + 1];
    rgba[i * 4 + 2] = sum[i * 3 + 2];
    rgba[i * 4 + 3] = 255;
  }
  return rgba;
}

/** A multiplex image's look: the picked channels, the tile query that asks
 * for them, and their ranges from the coarsest tile. */
export async function multiplexLook(base, image, info, headers = {}) {
  const names = (info.channels?.Multi?.channels ?? []).map((c) => c.name ?? "");
  const picks = pickChannels(names);
  const query = `?c=${picks.map((p) => p.index).join(",")}`;
  const level = info.levels.length - 1;
  const res = await fetch(`${base}/api/v1/images/${image}/tiles/${level}/0/0${query}`, { headers });
  if (!res.ok) throw new Error(`channel tile: ${res.status}`);
  const tile = decodeChannels(await res.arrayBuffer());
  const ranges = picks.map((p) => {
    const at = tile.channels.indexOf(p.index);
    return at < 0 ? [0, 1] : channelRange(tile.planes[at]);
  });
  return { picks, query, ranges, names: picks.map((p) => names[p.index]) };
}

/** A name reduced for comparing: ASCII letters and digits, lower case, so
 * `α-SMA` is `sma` and `Ki-67` is `ki67` (as patina-core's views). */
const markerKey = (s) => String(s ?? "").toLowerCase().replace(/[^a-z0-9]/g, "");

/** Whether a channel called `name` is `marker`: the whole name, or one of
 * its parts split at `_` or spaces (`05_CD45_Argo555L` is CD45, not CD4);
 * Autofluorescence also matches `AF1`. */
export function isMarker(name, marker) {
  const m = markerKey(marker);
  if (!m) return false;
  if (markerKey(name) === m) return true;
  return String(name ?? "")
    .split(/[_ ]/)
    .map(markerKey)
    .some((p) => p === m || (m === "autofluorescence" && /^af\d*$/.test(p)));
}

/** The channel names people see: a dataset's mapping, kept with the slide
 * (patina-core's mapping), gives published names (`06_CD68_Argo535`) their
 * clean ones (CD68). Names it does not know, or a slide without one, stay
 * as published. */
export function cleanNames(slide, names) {
  const kv = (slide?.metadata ?? []).find((m) => m.source === "mapping" && m.key === "Channel mapping");
  let cards = [];
  try {
    cards = JSON.parse(kv?.value ?? "{}").channels ?? [];
  } catch {}
  return names.map((n) => cards.find((c) => c.published === n)?.label || n);
}

/** A saved channel view (`{name, channels: [{marker, color}]}`) as a look
 * for an image with channels `names`, with each channel's range from the
 * slide's saved display when it has one, else from `fallback` (a look whose
 * ranges are known). Null when fewer than two of its markers are there. */
export function viewLook(view, names, display, fallback) {
  const picks = [];
  for (const c of view.channels ?? []) {
    const i = names.findIndex((n) => isMarker(n, c.marker));
    if (i >= 0 && !picks.some((p) => p.index === i)) picks.push({ index: i, color: c.color });
  }
  if (picks.length < Math.min(2, (view.channels ?? []).length) || !picks.length) return null;
  const ranges = picks.map((p) => {
    const d = display?.channels?.[p.index];
    if (d && d.max > d.min) return [d.min, d.max];
    const k = fallback?.picks?.findIndex((q) => q.index === p.index) ?? -1;
    return k >= 0 ? fallback.ranges[k] : [0, 65535];
  });
  return { picks, query: `?c=${picks.map((p) => p.index).join(",")}`, ranges, names: picks.map((p) => names[p.index]), view: view.name };
}

/** A canvas showing a channel tile in a look. */
export function channelCanvas(buf, look) {
  const tile = decodeChannels(buf);
  const c = document.createElement("canvas");
  c.width = tile.width;
  c.height = tile.height;
  c.getContext("2d").putImageData(new ImageData(composite(tile, look.picks, look.ranges), tile.width, tile.height), 0, 0);
  return c;
}

const MAX_LOADS = 6;

/** A feature's colour: its class's, else red as in the full viewer. */
function featureColor(f) {
  const c = f.properties?.classification?.color ?? f.properties?.color;
  return Array.isArray(c) && c.length >= 3 ? c : [220, 40, 40];
}

/** Annotation outlines in slide coordinates (the context is already
 * scaled), with a light fill for areas. */
function paintFeatures(ctx, features, scale, dpr) {
  const line = 2 / scale;
  ctx.lineJoin = "round";
  ctx.lineCap = "round";
  const ring = (pts) => {
    pts.forEach(([x, y], i) => (i ? ctx.lineTo(x, y) : ctx.moveTo(x, y)));
  };
  for (const f of features) {
    const g = f.geometry;
    if (!g) continue;
    const [r, gr, b] = featureColor(f);
    ctx.strokeStyle = `rgb(${r},${gr},${b})`;
    ctx.fillStyle = `rgba(${r},${gr},${b},0.15)`;
    ctx.lineWidth = line;
    const polys = g.type === "Polygon" ? [g.coordinates] : g.type === "MultiPolygon" ? g.coordinates : [];
    for (const poly of polys) {
      ctx.beginPath();
      for (const rg of poly) {
        ring(rg);
        ctx.closePath();
      }
      ctx.fill("evenodd");
      ctx.stroke();
    }
    const lines = g.type === "LineString" ? [g.coordinates] : g.type === "MultiLineString" ? g.coordinates : [];
    for (const l of lines) {
      ctx.beginPath();
      ring(l);
      ctx.stroke();
    }
    const points = g.type === "Point" ? [g.coordinates] : g.type === "MultiPoint" ? g.coordinates : [];
    if (points.length) {
      ctx.fillStyle = `rgb(${r},${gr},${b})`;
      ctx.beginPath();
      for (const [x, y] of points) {
        ctx.moveTo(x + 4 / scale, y);
        ctx.arc(x, y, 4 / scale, 0, 2 * Math.PI);
      }
      ctx.fill();
      ctx.strokeStyle = "rgba(255,255,255,0.9)";
      ctx.lineWidth = 1.2 / scale;
      ctx.stroke();
    }
  }
}

/** What the quick look can draw over a slide: its annotations (cell
 * detections and slide QC's outlines are left to the full viewer). Missing parts are left out,
 * never an error. */
export async function slideOverlay(base, project, slide) {
  const enc = encodeURIComponent;
  const at = `${base}/api/v1/projects/${enc(project)}/slides/${enc(slide)}`;
  const get = (path) =>
    fetch(path)
      .then((r) => (r.ok && r.status !== 204 ? r.json() : null))
      .catch(() => null);
  const ann = await get(`${at}/annotations`);
  // The annotations answer is {revision, features: FeatureCollection}.
  const fc = ann?.features?.features ?? ann?.features ?? [];
  const features = Array.isArray(fc) ? fc.filter((f) => f?.properties?.objectType !== "detection" && !f?.properties?.qc) : [];
  if (!features.length) return null;
  return { features };
}

/** Point `img` at a tile. In a browser left out of the counts it is fetched
 * by script, which can say so to the Worker and a plain image cannot. */
async function setSource(img, url) {
  if (!globalThis.patinaNotCounted) {
    img.src = url;
    return;
  }
  try {
    const r = await fetch(url);
    if (!r.ok) throw new Error(String(r.status));
    const at = URL.createObjectURL(await r.blob());
    for (const e of ["load", "error"]) img.addEventListener(e, () => URL.revokeObjectURL(at), { once: true });
    img.src = at;
  } catch {
    img.src = "data:,"; // so that the image reports an error, as it would
  }
}

export class QuickLook {
  /**
   * @param {HTMLElement} host  element to fill; it gets a canvas
   * @param {object} opts  { base: API origin ("" for this site), wheel:
   *   true to zoom with the mouse wheel (the default), "modifier" to zoom
   *   only with Ctrl or ⌘ held (or a trackpad pinch) and leave plain
   *   scrolling to the page, false never; onWheelHint() is called when a
   *   plain scroll passes the slide by in "modifier" mode; onReady(info) }
   */
  constructor(host, opts = {}) {
    this.host = host;
    this.base = opts.base ?? "";
    this.wheel = opts.wheel ?? true;
    this.onReady = opts.onReady;
    this.onWheelHint = opts.onWheelHint;
    this.overlay = null;
    this.showOverlay = true;
    this.canvas = document.createElement("canvas");
    this.canvas.className = "ql-canvas";
    this.canvas.setAttribute("aria-label", "Slide; drag to move, pinch or scroll to zoom");
    this.canvas.tabIndex = 0;
    host.append(this.canvas);
    this.ctx = this.canvas.getContext("2d");
    this.tiles = new Map(); // "image/level/col/row" -> {img, ok, failed}
    this.loading = 0;
    this.queue = [];
    this.pointers = new Map();
    this.info = null;
    this.image = null;
    this.frame = 0;
    this.bind();
    this.ro = new ResizeObserver(() => this.resize());
    this.ro.observe(host);
  }

  /** Show the multiplex image with another look (see [`viewLook`]):
   * its tiles are read again. */
  setLook(look) {
    if (!this.look || !look) return;
    this.look = look;
    this.tiles.clear();
    this.queue = [];
    this.draw();
  }

  /** Show an image by id; resolves once its info has loaded. */
  async open(image, view) {
    const res = await fetch(`${this.base}/api/v1/images/${image}/info`);
    if (!res.ok) throw new Error(`image info: ${res.status}`);
    const info = await res.json();
    this.look = isRgb(info) ? null : await multiplexLook(this.base, image, info);
    this.image = image;
    this.info = info;
    this.queue = [];
    this.resize();
    if (view) Object.assign(this, view);
    else this.fit();
    this.draw();
    this.onReady?.(info);
    return info;
  }

  get dpr() {
    return window.devicePixelRatio || 1;
  }

  resize() {
    const r = this.host.getBoundingClientRect();
    this.w = Math.max(1, r.width);
    this.h = Math.max(1, r.height);
    this.canvas.width = Math.round(this.w * this.dpr);
    this.canvas.height = Math.round(this.h * this.dpr);
    this.canvas.style.width = `${this.w}px`;
    this.canvas.style.height = `${this.h}px`;
    if (this.info && !this.scale) this.fit();
    this.clamp();
    this.draw();
  }

  /** The whole slide, centred. */
  fit() {
    if (!this.info) return;
    const l = this.info.levels[0];
    this.minScale = Math.min(this.w / l.width, this.h / l.height);
    this.scale = this.minScale;
    this.cx = l.width / 2;
    this.cy = l.height / 2;
    this.draw();
  }

  /** Centre on the tissue (the slide's darker pixels, found in the
   * coarsest level) and zoom in `k` times from the whole slide. */
  async focusTissue(k = 3) {
    const info = this.info;
    if (!info) return;
    const level = info.levels.length - 1;
    const l = info.levels[level];
    if (l.width > info.tile_size || l.height > info.tile_size) return;
    const url = `${this.base}/api/v1/images/${this.image}/tiles/${level}/0/0`;
    let img;
    if (this.look) {
      img = channelCanvas(await (await fetch(url + this.look.query)).arrayBuffer(), this.look);
    } else {
      img = new Image();
      await setSource(img, url);
      await img.decode();
    }
    const c = document.createElement("canvas");
    c.width = img.width;
    c.height = img.height;
    const g = c.getContext("2d", { willReadFrequently: true });
    if (this.look) {
      // Fluorescence: tissue is bright on black; flip it to read like glass.
      g.filter = "invert(1)";
    }
    g.drawImage(img, 0, 0);
    const px = g.getImageData(0, 0, c.width, c.height).data;
    const at = tissueCentre(px, c.width, c.height);
    if (!at) return;
    this.fit();
    this.cx = at[0] * l.downsample;
    this.cy = at[1] * l.downsample;
    this.zoom(k, this.w / 2, this.h / 2);
    // zoom() keeps the point under the centre, which is the tissue.
  }

  /** Zoom by `k` about a screen point. */
  zoom(k, sx = this.w / 2, sy = this.h / 2) {
    if (!this.info) return;
    const l = this.info.levels[0];
    this.minScale = Math.min(this.w / l.width, this.h / l.height);
    const before = this.toSlide(sx, sy);
    this.scale = Math.min(2, Math.max(this.minScale * 0.8, this.scale * k));
    const after = this.toSlide(sx, sy);
    this.cx += before[0] - after[0];
    this.cy += before[1] - after[1];
    this.clamp();
    this.draw();
  }

  pan(dx, dy) {
    this.cx -= dx / this.scale;
    this.cy -= dy / this.scale;
    this.clamp();
    this.draw();
  }

  toSlide(sx, sy) {
    return [this.cx + (sx - this.w / 2) / this.scale, this.cy + (sy - this.h / 2) / this.scale];
  }

  clamp() {
    if (!this.info || !this.scale) return;
    const l = this.info.levels[0];
    // Along an axis where the whole slide fits, keep it centred; along one
    // where it does not, stop at its edges rather than show empty space.
    const axis = (c, size, view) => {
      const half = view / 2 / this.scale;
      return size <= 2 * half ? size / 2 : Math.min(size - half, Math.max(half, c));
    };
    this.cx = axis(this.cx, l.width, this.w);
    this.cy = axis(this.cy, l.height, this.h);
  }

  /** Draw annotations (GeoJSON features with QuPath-style
   * `classification.color`) over the slide; null for none. */
  setOverlay(overlay) {
    this.overlay = overlay;
    this.draw();
  }

  bind() {
    const c = this.canvas;
    c.style.touchAction = "none";
    c.addEventListener("pointerdown", (e) => {
      c.setPointerCapture(e.pointerId);
      this.pointers.set(e.pointerId, [e.offsetX, e.offsetY]);
      const now = performance.now();
      if (this.pointers.size === 1 && now - (this.lastTap ?? 0) < 300) this.zoom(2, e.offsetX, e.offsetY);
      this.lastTap = now;
    });
    const up = (e) => {
      this.pointers.delete(e.pointerId);
      this.pinch = null;
    };
    c.addEventListener("pointerup", up);
    c.addEventListener("pointercancel", up);
    c.addEventListener("pointermove", (e) => {
      const p = this.pointers.get(e.pointerId);
      if (!p) return;
      const q = [e.offsetX, e.offsetY];
      if (this.pointers.size === 1) {
        this.pan(q[0] - p[0], q[1] - p[1]);
      } else if (this.pointers.size === 2) {
        this.pointers.set(e.pointerId, q);
        const [a, b] = [...this.pointers.values()];
        const d = Math.hypot(a[0] - b[0], a[1] - b[1]);
        const mid = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
        if (this.pinch) {
          this.pan(mid[0] - this.pinch.mid[0], mid[1] - this.pinch.mid[1]);
          this.zoom(d / this.pinch.d, mid[0], mid[1]);
        }
        this.pinch = { d, mid };
        return;
      }
      this.pointers.set(e.pointerId, q);
    });
    c.addEventListener(
      "wheel",
      (e) => {
        if (!this.wheel) return;
        // Browsers send a trackpad pinch as a wheel event with ctrlKey.
        if (this.wheel === "modifier" && !e.ctrlKey && !e.metaKey) {
          this.onWheelHint?.();
          return;
        }
        e.preventDefault();
        this.zoom(Math.exp(-e.deltaY * 0.0015), e.offsetX, e.offsetY);
      },
      { passive: false },
    );
    c.addEventListener("keydown", (e) => {
      const step = 60;
      const keys = {
        "+": () => this.zoom(1.5),
        "=": () => this.zoom(1.5),
        "-": () => this.zoom(1 / 1.5),
        "0": () => this.fit(),
        ArrowLeft: () => this.pan(step, 0),
        ArrowRight: () => this.pan(-step, 0),
        ArrowUp: () => this.pan(0, step),
        ArrowDown: () => this.pan(0, -step),
      };
      if (keys[e.key]) {
        e.preventDefault();
        keys[e.key]();
      }
    });
  }

  /** Draw on the next animation frame. */
  draw() {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.paint();
    });
  }

  tile(level, col, row) {
    const key = `${this.image}/${level}/${col}/${row}`;
    let t = this.tiles.get(key);
    if (!t) {
      t = { img: null, ok: false, failed: false, key, level, col, row, image: this.image };
      this.tiles.set(key, t);
      this.queue.push(t);
      this.pump();
    }
    return t;
  }

  pump() {
    while (this.loading < MAX_LOADS && this.queue.length) {
      // The newest wish first: what is on screen now.
      const t = this.queue.pop();
      if (t.image !== this.image) continue;
      this.loading++;
      const url = `${this.base}/api/v1/images/${t.image}/tiles/${t.level}/${t.col}/${t.row}`;
      const done = (img) => {
        if (img) {
          t.img = img;
          t.ok = true;
        } else t.failed = true;
        this.loading--;
        this.draw();
        this.pump();
      };
      if (this.look) {
        const look = this.look;
        fetch(url + look.query)
          .then((r) => (r.ok ? r.arrayBuffer() : Promise.reject(new Error(String(r.status)))))
          .then((b) => done(channelCanvas(b, look)))
          .catch(() => done(null));
        continue;
      }
      const img = new Image();
      img.decoding = "async";
      img.onload = () => done(img);
      img.onerror = () => done(null);
      setSource(img, url);
    }
    if (this.tiles.size > 1500) {
      for (const [k, t] of this.tiles) {
        if (this.tiles.size <= 1000) break;
        if (t.ok || t.failed) this.tiles.delete(k);
      }
    }
  }

  paint() {
    const { ctx, info } = this;
    const dpr = this.dpr;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, this.canvas.width, this.canvas.height);
    if (!info) return;
    const view = {
      x: this.cx - this.w / 2 / this.scale,
      y: this.cy - this.h / 2 / this.scale,
      w: this.w / this.scale,
      h: this.h / this.scale,
    };
    const finest = pickLevel(info.levels, this.scale * dpr);
    const coarsest = info.levels.length - 1;
    const ts = info.tile_size;
    // Coarse to fine: finer tiles cover coarser ones as they arrive, and a
    // missing fine tile leaves the coarser one showing.
    for (let level = coarsest; level >= finest; level--) {
      const d = info.levels[level].downsample;
      for (const [c, r] of visibleTiles(info, level, view)) {
        const t = this.tile(level, c, r);
        if (!t.ok) continue;
        const x = (c * ts * d - view.x) * this.scale * dpr;
        const y = (r * ts * d - view.y) * this.scale * dpr;
        const s = d * this.scale * dpr;
        // A hair of overlap hides seams between tiles.
        ctx.drawImage(t.img, Math.floor(x), Math.floor(y), Math.ceil(t.img.width * s) + 1, Math.ceil(t.img.height * s) + 1);
      }
    }
    if (this.overlay && this.showOverlay) {
      ctx.save();
      ctx.setTransform(this.scale * dpr, 0, 0, this.scale * dpr, -view.x * this.scale * dpr, -view.y * this.scale * dpr);
      if (this.overlay.features?.length) paintFeatures(ctx, this.overlay.features, this.scale, dpr);
      ctx.restore();
    }
    this.onPaint?.(view);
  }

  destroy() {
    this.ro.disconnect();
    this.canvas.remove();
  }
}
