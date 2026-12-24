// Zoom benchmark for the web viewer. Paste into the page (or evaluate it
// with Playwright / Claude in Chrome) once a slide is open:
//
//   await patinaZoomBench({ center: [18000, 26000] })
//
// It zooms in step by step towards `center`, waiting at each step until no
// tile has arrived for `quietMs`, then runs a continuous zoom and a pan
// while timing animation frames. It returns one JSON report:
//   steps[]   zoom, level, ms to settle, tile requests, MB over the wire
//   zoomAnim  frame times during a continuous zoom (main-thread jank)
//   pan       frame times during a pan at mid zoom
//   longTasks main-thread tasks over 50 ms, count and total ms
// Tile requests are read from the Resource Timing buffer, so it measures
// what the browser fetched, cached or not.
(() => {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const tileEntries = () =>
    performance.getEntriesByType("resource").filter((e) => /\/tiles\/\d+\/\d+\/\d+/.test(e.name));

  async function settle(quietMs, timeoutMs) {
    const t0 = performance.now();
    let last = -1;
    let lastChange = performance.now();
    for (;;) {
      await sleep(100);
      const s = await patina.state();
      // tiles_loading (newer viewers) also counts tiles asked for but not
      // arrived, which a quiet network alone does not show.
      const n = s.tiles_read + tileEntries().length * 1e6;
      if (n !== last || s.tiles_loading) {
        last = n;
        lastChange = performance.now();
      }
      if (performance.now() - lastChange >= quietMs) return lastChange - t0;
      if (performance.now() - t0 > timeoutMs) return null;
    }
  }

  function frames(seconds, step) {
    return new Promise((resolve) => {
      const dts = [];
      let prev = performance.now();
      const start = prev;
      function tick(now) {
        dts.push(now - prev);
        prev = now;
        const t = (now - start) / 1000;
        if (t >= seconds) {
          dts.sort((a, b) => a - b);
          const n = dts.length;
          resolve({
            frames: n,
            fps: +(n / seconds).toFixed(1),
            p50_ms: +dts[Math.floor(n * 0.5)].toFixed(1),
            p95_ms: +dts[Math.floor(n * 0.95)].toFixed(1),
            worst_ms: +dts[n - 1].toFixed(1),
          });
          return;
        }
        step(t);
        requestAnimationFrame(tick);
      }
      requestAnimationFrame(tick);
    });
  }

  window.patinaZoomBench = async function ({
    center,
    zooms = [0.01, 0.03, 0.06, 0.12, 0.25, 0.5, 1.0],
    quietMs = 600,
    timeoutMs = 60000,
    animSeconds = 4,
  } = {}) {
    await patina.ready;
    const st0 = await patina.state();
    center = center ?? [st0.width / 2, st0.height / 2];
    performance.setResourceTimingBufferSize(100000);
    const long = { count: 0, ms: 0 };
    const obs = new PerformanceObserver((l) =>
      l.getEntries().forEach((e) => {
        long.count++;
        long.ms += e.duration;
      }),
    );
    try {
      obs.observe({ type: "longtask", buffered: false });
    } catch {}

    const steps = [];
    for (const zoom of zooms) {
      const before = tileEntries().length;
      const bytesBefore = tileEntries().reduce((a, e) => a + (e.transferSize || e.encodedBodySize || 0), 0);
      const t0 = performance.now();
      await patina.act("view.set", { center, zoom });
      const ms = await settle(quietMs, timeoutMs);
      const ents = tileEntries().slice(before);
      const bytes = tileEntries().reduce((a, e) => a + (e.transferSize || e.encodedBodySize || 0), 0) - bytesBefore;
      const s = await patina.state();
      steps.push({
        zoom,
        level: s.level,
        settle_ms: ms === null ? "timeout" : Math.round(ms),
        tiles: ents.length,
        mb: +(bytes / 1e6).toFixed(2),
        slowest_tile_ms: Math.round(Math.max(0, ...ents.map((e) => e.duration))),
        wall_ms: Math.round(performance.now() - t0),
      });
    }

    // Continuous zoom out and back in about the same point.
    await patina.act("view.set", { center, zoom: 0.5 });
    await settle(quietMs, timeoutMs);
    const z0 = 0.5, z1 = 0.02;
    let busy = false;
    const zoomAnim = await frames(animSeconds, (t) => {
      if (busy) return;
      const f = t / animSeconds;
      const u = f < 0.5 ? f * 2 : 2 - f * 2;
      const zoom = z0 * Math.pow(z1 / z0, u);
      busy = true;
      patina.act("view.set", { center, zoom }).finally(() => (busy = false));
    });

    await patina.act("view.set", { center, zoom: 0.25 });
    await settle(quietMs, timeoutMs);
    const pan = await frames(animSeconds, (t) => {
      if (busy) return;
      busy = true;
      patina
        .act("view.set", { center: [center[0] + 6000 * Math.sin(t * 1.5), center[1]], zoom: 0.25 })
        .finally(() => (busy = false));
    });
    obs.disconnect();
    const s = await patina.state();
    return {
      ua: navigator.userAgent,
      dpr: devicePixelRatio,
      canvas: s.canvas,
      steps,
      zoomAnim,
      pan,
      longTasks: { count: long.count, ms: Math.round(long.ms) },
      detections: s.detections,
      gpu_channel_mb: s.gpu_channel_bytes ? +(s.gpu_channel_bytes / 1e6).toFixed(0) : null,
    };
  };
})();
