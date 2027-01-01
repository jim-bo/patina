<script>
  // Compare: a second slide beside this one, side by side (stacked on a
  // phone), moving together or each on its own. Where the project holds an
  // alignment of the two (made in the Patina app: automatic, or from
  // matching points), they can move through it, and the other slide can be
  // laid over this one. A lens shows either slide over the other.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { route, go, href } from "../lib/router.svelte.js";
  import { flip } from "../lib/flip.svelte.js";
  import { nameOf } from "../lib/images.svelte.js";
  import { scanTitle } from "../lib/cases.js";
  import { tours, loadTours, prepared } from "../lib/tour.svelte.js";
  import { ui, act, keys } from "../lib/shell.svelte.js";
  let state = $state(null);
  const refresh = () => run("compare.state").then((s) => (state = s)).catch(() => (state = null));
  $effect(() => {
    keys.mode;
    keys.slide;
    // Also when a slide is put here from the list or the strip.
    keys.panes;
    refresh();
  });
  const others = $derived(ui.slides.filter((s) => s.id !== route.slide));
  const panes = $derived(state?.panes ?? []);
  const other = $derived(panes[1]?.slide ?? panes[1]?.id ?? "");
  // From the page, which knows at once when a link or a key changed it.
  const link = $derived(viewer.page?.link ?? state?.link?.mode ?? "off");
  const stacked = $derived(state?.rows === 2 || state?.layout?.[0] === 2);
  // A scan of the same patient goes beside the slide instead of into a pane.
  const scans = $derived(flip.patient?.scans ?? []);
  async function open(id) {
    if (scans.some((s) => s.key === id)) return go(href.beside(route.project, route.slide, id));
    if (route.scan) {
      go(href.slide(route.project, route.slide));
      for (let i = 0; i < 100 && viewer.page?.series?.show === "beside"; i++) await new Promise((r) => setTimeout(r, 50));
    }
    if (!id) {
      await act("compare.layout", { rows: 1, cols: 1 });
    } else {
      await act("compare.open", { slide: id, pane: 1 });
      if (ui.phone) await act("compare.layout", { rows: 2, cols: 1 });
    }
    refresh();
  }
  const arrange = (rows, cols) => act("compare.layout", { rows, cols }).then(refresh);
  const linkTo = (mode) => act("compare.link", { mode }).then(refresh);
  // Alignments between this slide and the other one, either way round.
  const aligned = $derived(
    (state?.registrations ?? []).filter(
      (r) => [r.fixed, r.moving].map(String).includes(String(route.slide)) && [r.fixed, r.moving].map(String).includes(String(other)),
    ),
  );
  // The one in use: the newest, and a failed one only when there is no other.
  const failed = (r) => r.status === "failed";
  const best = $derived(
    [...aligned].sort((a, b) => failed(a) - failed(b) || String(b.updated_at).localeCompare(String(a.updated_at)))[0],
  );
  // In a guided demo Register brings what the Mac app found for the pair.
  const ready = $derived(prepared(route.slide, other));
  const register = () => act("registration.use", { record: $state.snapshot(ready) }).then(refresh);
  loadTours();
  const lesson = $derived(tours.list.find((t) => t.area === "Registration" && route.project !== `guide.${t.id}`));
  const overlay = $derived(state?.overlay);
  const lens = $derived(state?.lens?.mode ?? "off");
  let opacity = $state(0.5);
  const lay = (on) => act("compare.overlay", on ? { slide: String(other), opacity } : { remove: true }).then((s) => s && (state = s));
  const fade = (v) => {
    opacity = v;
    if (overlay) act("compare.overlay", { slide: String(other), opacity: v }).then((s) => s && (state = s));
  };
  const lensTo = (m) => (m === "off" ? act("compare.lens-off") : act("compare.lens", { mode: m })).then(refresh);
</script>
<div class="compare">
  <label>Compare with
    <select value={route.scan ?? others.find((s) => s.id === other || s.name === other)?.id ?? ""} onchange={(e) => open(e.currentTarget.value)}>
      <option value="">{scans.length ? "Pick a scan or slide…" : "Pick a slide…"}</option>
      {#if scans.length}<optgroup label="This patient's scans">{#each scans as s (s.key)}<option value={s.key}>{scanTitle(s, null, nameOf(s))}</option>{/each}</optgroup>{/if}
      {#each others as s (s.id)}<option value={s.id}>{s.name}</option>{/each}
    </select>
  </label>
  {#if panes.length > 1}
    <div class="seg" role="group" aria-label="How to show them">
      <button aria-pressed={!stacked} onclick={() => arrange(1, 2)}>Side by side</button>
      <button aria-pressed={stacked} onclick={() => arrange(2, 1)}>Stacked</button>
    </div>
    <div class="seg" role="group" aria-label="How they move">
      <button aria-pressed={link === "off"} onclick={() => linkTo("off")}>Unlinked</button>
      <button aria-pressed={link !== "off" && link !== "registered"} onclick={() => linkTo("physical")}>Linked</button>
      {#if aligned.length}<button aria-pressed={link === "registered"} onclick={() => linkTo("registered")}>Registered</button>{/if}
    </div>
    <p class="facts">{link === "off" ? "The two slides pan and zoom independently." : link === "registered" ? "The two slides pan and zoom together through the registration, rotated to the same orientation." : "The two slides pan and zoom together, by position on the glass."}</p>
    <!-- The viewer draws them on the main slide alone. -->
    <p class="facts">Annotations and cells show on the {stacked ? "upper" : "left"} slide only. To see the other slide's, open it by itself.</p>
    {#if aligned.length}
      <h3>Registration</h3>
      <p class="facts">{best.method === "landmarks" ? "From landmarks" : `Automatic, ${best.method.replace("_", "-")}`}{best.trust ? `: ${best.trust}` : ""}.</p>
      <label class="check"><input type="checkbox" checked={!!overlay} onchange={(e) => lay(e.currentTarget.checked)} /> Overlay the other slide</label>
      {#if overlay}
        <div class="opacity"><span>Opacity</span><input type="range" min="0" max="1" step="0.05" value={overlay.opacity ?? opacity} aria-label="Opacity" oninput={(e) => fade(Number(e.currentTarget.value))} /><span>{Math.round((overlay.opacity ?? opacity) * 100)}%</span></div>
      {/if}
    {:else if ready}
      <button class="solid" onclick={register}>Register</button>
    {:else}
      <p class="facts">These two slides are not registered in Patina.{link === "off" ? " Linked moves them together by position on the glass." : ""} The Patina app can register slides of a project kept on your computer; projects on a server don't hold registrations yet.</p>
    {/if}
    {#if others.length > 1 && !ui.phone}<p class="facts">To replace a slide, drag another from the strip onto it.</p>{/if}
    <h3>Lens</h3>
    <div class="seg" role="group" aria-label="Lens">
      <button aria-pressed={lens === "off"} onclick={() => lensTo("off")}>No lens</button>
      <button aria-pressed={lens === "registered"} onclick={() => lensTo("registered")}>Lens</button>
      <button aria-pressed={lens === "split"} onclick={() => lensTo("split")}>Split lens</button>
    </div>
    {#if lens !== "off"}<p class="facts">{ui.phone ? "Hold a finger on" : "Point at"} either slide to see the other one there.{aligned.length ? "" : " They are not registered, so it shows the same position on the glass."}</p>{/if}
    <button class="quiet" onclick={() => open("")}>Stop comparing</button>
  {:else if route.scan}
    <p class="facts">The scan and the slide move on their own: Patina does not know where on the scan the slide was cut.</p>
  {:else if !others.length && !scans.length}
    <p class="facts">This project has only one slide.</p>
  {/if}
  {#if lesson}<p class="facts"><a href={href.tour(lesson.id)}>Show me how</a>: register an H&E to its immunofluorescence, step by step.</p>{/if}
</div>
