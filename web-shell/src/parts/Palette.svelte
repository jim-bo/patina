<script>
  // Find anything: one search over what you can do here (the viewer's
  // commands that need no further input and work in this page), the
  // project's slides, the slide's annotations and the five tasks.
  // Ctrl/Cmd+K opens it.
  import { viewer, reason, run } from "../lib/viewer.svelte.js";
  import { titleOf, images } from "../lib/images.svelte.js";
  import { flip, open, next, sideBySide } from "../lib/flip.svelte.js";
  import { ui, drawn, act, tasks, setTask, pick, featureName } from "../lib/shell.svelte.js";
  import { toDecide } from "../lib/phi.js";
  import { route } from "../lib/router.svelte.js";
  import Icon from "./Icon.svelte";

  let q = $state(""), at = $state(0), box, opener;
  // The viewer says which commands belong here (`listed`): not those only
  // programs use, nor those that open a panel this page draws itself.
  const here = new Set((viewer.page?.commands ?? []).filter((c) => c.listed !== false).map((c) => c.id));
  const commands = (window.patina?.tools?.() ?? [])
    .filter((t) => here.has(t.command) && !(t.inputSchema?.required ?? []).length)
    .map((t) => ({ group: t.menu || "Other", name: t.title || t.command, hint: t.description, id: t.command }));
  const slide = $derived(ui.slides.find((s) => String(s.id) === String(route.slide)));
  const all = $derived([
    ...tasks().map(([id, n]) => ({ group: "Tasks", name: n, run: () => setTask(id) })),
    ...(flip.kinds.length > 1 ? [{ group: "This patient", name: "Next kind of image", run: next }] : []),
    ...(flip.pair ? [{ group: "This patient", name: "Scan and slide side by side", run: sideBySide }] : []),
    ...(toDecide(slide) && tasks().some(([id]) => id === "review") ? [{ group: "This slide", name: "Patient information (PHI): why it is marked, and where to decide", run: () => setTask("review") }] : []),
    ...images.scans.map((s) => ({ group: "Scans", name: titleOf(s), run: () => open(s) })),
    ...ui.slides.map((s) => ({ group: "Slides", name: s.name, run: () => open(s) })),
    ...drawn().map((f) => ({ group: "Annotations", name: featureName(f), run: () => pick(f) })),
    ...commands.map((c) => ({ ...c, run: () => act(c.id), off: reason(c.id) })),
    { group: "Go", name: "Home", run: () => (location.hash = "/") },
  ]);
  // The genes counted in the slide's cells.
  let genes = $state([]);
  $effect(() => {
    const search = q.trim();
    if (!search || !viewer.page?.slide?.genes) return void (genes = []);
    let gone = false;
    run("genes.list", { search, limit: 5 })
      .then((r) => gone || (genes = r.found.map((g) => ({ group: "Genes", name: `Colour cells by ${g.name}`, hint: g.id, run: () => act("detections.color-by", { by: g.id }) }))))
      .catch(() => gone || (genes = []));
    return () => (gone = true);
  });
  const words = $derived(q.trim().toLowerCase().split(/\s+/).filter(Boolean));
  const hits = $derived(
    (words.length ? [...genes, ...all].filter((c) => c.group === "Genes" || words.every((w) => `${c.group} ${c.name} ${c.id ?? ""}`.toLowerCase().includes(w))) : all.filter((c) => c.group !== "Annotations" && c.group !== "Slides")).slice(0, 80),
  );
  $effect(() => { opener = document.activeElement; box.focus(); return () => opener?.focus?.({ preventScroll: true }); });
  // A phone's Back key closes it and stays on the page, as it does a dialog.
  $effect(() => {
    if (!window.CloseWatcher) return;
    const back = new CloseWatcher();
    back.onclose = () => (ui.palette = false);
    return () => back.destroy();
  });
  $effect(() => { q; at = 0; });
  function go(c) { if (c.off) return; ui.palette = false; c.run(); }
  function key(e) {
    if (e.key === "Escape") { ui.palette = false; return; }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      at = (at + (e.key === "ArrowDown" ? 1 : -1) + hits.length) % Math.max(1, hits.length);
      requestAnimationFrame(() => document.querySelector(".palette [aria-selected=true]")?.scrollIntoView({ block: "nearest" }));
    } else if (e.key === "Enter" && hits[at]) {
      // The focus goes back to the button that opened this, which the same
      // key press would press.
      e.preventDefault();
      go(hits[at]);
    }
  }
</script>
<div class="veil" role="presentation" onclick={(e) => e.target === e.currentTarget && (ui.palette = false)}>
  <div class="palette" role="dialog" aria-label="Find anything">
    <label><Icon name="search" /><input bind:this={box} bind:value={q} onkeydown={key} placeholder={viewer.page?.slide?.genes ? "Search genes, commands and slides" : "Search commands, slides and annotations"} autocomplete="off" aria-label="Find anything" /><button class="icon" aria-label="Close" onclick={() => (ui.palette = false)}><Icon name="close" /></button></label>
    <ul role="listbox" aria-label="Results">
      {#each hits as c, i}
        {#if !i || hits[i - 1].group !== c.group}<li class="group" role="presentation">{c.group}</li>{/if}
        <li role="option" aria-selected={i === at} aria-disabled={!!c.off}><button tabindex="-1" title={c.off ?? c.hint ?? ""} onclick={() => go(c)}><span>{c.name}</span>{#if c.off}<small>{c.off}</small>{/if}</button></li>
      {:else}<li class="empty">Nothing matches "{q}".</li>{/each}
    </ul>
  </div>
</div>
