// Quick look: a small pan-and-zoom slide viewer for phones and for the
// front page, with no dependencies. It reads the view-only site's API:
//   GET /api/v1/images/{id}/info                    levels and tile size
//   GET /api/v1/images/{id}/tiles/{level}/{col}/{row}
// Level 0 is full resolution. Tiles that are not on the site (404) are
// drawn from a coarser level instead, so a snapshot with only its coarsest
// levels rendered still works. The full viewer is /app/.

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

const MAX_LOADS = 6;

export class QuickLook {
  /**
   * @param {HTMLElement} host  element to fill; it gets a canvas
   * @param {object} opts  { base: API origin ("" for this site), wheel:
   *   zoom with the mouse wheel (default true), onReady(info) }
   */
  constructor(host, opts = {}) {
    this.host = host;
    this.base = opts.base ?? "";
    this.wheel = opts.wheel ?? true;
    this.onReady = opts.onReady;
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

  /** Show an image by id; resolves once its info has loaded. */
  async open(image, view) {
    const res = await fetch(`${this.base}/api/v1/images/${image}/info`);
    if (!res.ok) throw new Error(`image info: ${res.status}`);
    const info = await res.json();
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
    const img = new Image();
    img.src = `${this.base}/api/v1/images/${this.image}/tiles/${level}/0/0`;
    await img.decode();
    const c = document.createElement("canvas");
    c.width = img.width;
    c.height = img.height;
    const g = c.getContext("2d", { willReadFrequently: true });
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
    this.cx = Math.min(l.width, Math.max(0, this.cx));
    this.cy = Math.min(l.height, Math.max(0, this.cy));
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
      const img = new Image();
      img.decoding = "async";
      img.onload = () => {
        t.img = img;
        t.ok = true;
        this.loading--;
        this.draw();
        this.pump();
      };
      img.onerror = () => {
        t.failed = true;
        this.loading--;
        this.draw();
        this.pump();
      };
      img.src = `${this.base}/api/v1/images/${t.image}/tiles/${t.level}/${t.col}/${t.row}`;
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
    this.onPaint?.(view);
  }

  destroy() {
    this.ro.disconnect();
    this.canvas.remove();
  }
}
