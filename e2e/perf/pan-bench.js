// Pan benchmark for the web viewer: reproduces the stutter people see when
// they drag a large multiplex slide (ORION) around. Paste into the page (or
// evaluate it with Playwright / Claude in Chrome) once a slide is open:
//
//   await patinaPanBench({ zooms: [0.04, 0.12, 0.5] })
//
// At each zoom it pans the view at a steady hand speed (`speed` screen
// points a second, as a mouse drag would) along a line through the tissue,
// four times, so the cost can be split by cause:
//   fresh      new ground, cells shown    (what a person does)
//   cached     back over the same ground  (no tile arrives: drawing only)
//   no_cells   same ground, cells hidden  (drawing without the cell layer)
//   fresh_nc   new ground, cells hidden   (tile decoding without cells)
// For each pass it reports frame times (p50, p95, worst, frames over 25
// and 50 ms, that is, visibly dropped frames on a 60 Hz screen), main-thread
// long tasks and the tiles that arrived. Run it in the person's own browser
// for real numbers: headless Chromium draws on a software GPU.
(() => {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

  async function settle(quietMs = 600, timeoutMs = 60000) {
    const t0 = performance.now();
    let last = -1;
    let lastChange = performance.now();
    for (;;) {
      await sleep(100);
      const s = await patina.state();
      if (s.tiles_read !== last || s.tiles_loading) {
        last = s.tiles_read;
        lastChange = performance.now();
      }
      if (performance.now() - lastChange >= quietMs) return;
      if (performance.now() - t0 > timeoutMs) return;
    }
  }

  function summary(dts, seconds) {
    const s = [...dts].sort((a, b) => a - b);
    const n = s.length;
    const q = (f) => +s[Math.min(n - 1, Math.floor(n * f))].toFixed(1);
    return {
      frames: n,
      fps: +(n / seconds).toFixed(1),
      p50_ms: q(0.5),
      p95_ms: q(0.95),
      p99_ms: q(0.99),
      worst_ms: +s[n - 1].toFixed(1),
      over_25ms: dts.filter((d) => d > 25).length,
      over_50ms: dts.filter((d) => d > 50).length,
      over_100ms: dts.filter((d) => d > 100).length,
    };
  }

  // Pan from `from` to `to` (slide pixels) at `speed` screen points/s,
  // moving the view every animation frame, and time the frames.
  async function pan(from, to, zoom, speed) {
    const dist = Math.hypot(to[0] - from[0], to[1] - from[1]) * zoom;
    const seconds = dist / speed;
    await patina.act("view.set", { center: from, zoom });
    await sleep(300);
    const s0 = await patina.state();
    const long = { count: 0, ms: 0, worst: 0 };
    const obs = new PerformanceObserver((l) =>
      l.getEntries().forEach((e) => {
        long.count++;
        long.ms += e.duration;
        long.worst = Math.max(long.worst, e.duration);
      }),
    );
    try {
      obs.observe({ type: "longtask", buffered: false });
    } catch {}
    const dts = [];
    await new Promise((resolve) => {
      let prev = performance.now();
      const start = prev;
      let busy = false;
      function tick(now) {
        dts.push(now - prev);
        prev = now;
        const f = Math.min(1, (now - start) / 1000 / seconds);
        if (!busy) {
          busy = true;
          const c = [from[0] + (to[0] - from[0]) * f, from[1] + (to[1] - from[1]) * f];
          patina.act("view.set", { center: c, zoom }).finally(() => (busy = false));
        }
        if (f >= 1) return resolve();
        requestAnimationFrame(tick);
      }
      requestAnimationFrame(tick);
    });
    dts.shift(); // the first gap is from before the pan
    obs.disconnect();
    const s1 = await patina.state();
    return {
      ...summary(dts, seconds),
      seconds: +seconds.toFixed(1),
      tiles_arrived: s1.tiles_read - s0.tiles_read,
      long_tasks: { count: long.count, ms: Math.round(long.ms), worst_ms: Math.round(long.worst) },
      // Kept for plotting: frame times in order.
      dts: dts.map((d) => +d.toFixed(1)),
    };
  }

  async function setCells(show) {
    const s = await patina.state();
    const hidden = s.hidden_layers.includes("Detections");
    if (hidden === show) await patina.run("view.detections", {});
    await sleep(200);
  }

  window.patinaPanBench = async function ({
    zooms = [0.04, 0.12, 0.5],
    speed = 600,
    // Two horizontal lines across the tissue, as fractions of the slide.
    rows = [0.45, 0.55],
    span = [0.3, 0.7],
    keepDts = false,
  } = {}) {
    await patina.ready;
    const st = await patina.state();
    const W = st.width,
      H = st.height;
    const line = (row) => [
      [W * span[0], H * row],
      [W * span[1], H * row],
    ];
    const out = [];
    for (const zoom of zooms) {
      // Pan only as far as the screen-time budget allows (about 4 s).
      const [a0, a1] = line(rows[0]);
      const [b0, b1] = line(rows[1]);
      const maxLen = (speed * 4) / zoom;
      const clip = (p, q) => {
        const len = Math.hypot(q[0] - p[0], q[1] - p[1]);
        const f = Math.min(1, maxLen / len);
        return [p, [p[0] + (q[0] - p[0]) * f, p[1] + (q[1] - p[1]) * f]];
      };
      const [A0, A1] = clip(a0, a1);
      const [B0, B1] = clip(b0, b1);
      // Start from a settled screen, as a person would.
      await setCells(true);
      await patina.act("view.set", { center: A0, zoom });
      await settle();
      const r = { zoom, level: (await patina.state()).level };
      r.fresh = await pan(A0, A1, zoom, speed);
      await settle();
      r.cached = await pan(A0, A1, zoom, speed);
      await setCells(false);
      r.no_cells = await pan(A0, A1, zoom, speed);
      await patina.act("view.set", { center: B0, zoom });
      await settle();
      r.fresh_nc = await pan(B0, B1, zoom, speed);
      await setCells(true);
      if (!keepDts) for (const k of ["fresh", "cached", "no_cells", "fresh_nc"]) delete r[k].dts;
      out.push(r);
    }
    const s = await patina.state();
    return {
      ua: navigator.userAgent,
      dpr: devicePixelRatio,
      canvas: s.canvas,
      detections: s.detections,
      speed,
      runs: out,
    };
  };
})();
