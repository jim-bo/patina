<script>
  // Projects as cards, each with a cover from its first slide.
  import { api, thumbnail } from "../lib/api.js";
  import { href } from "../lib/router.svelte.js";
  import { levelHere } from "../lib/organise.svelte.js";
  import { newFrom, newWords } from "../lib/news.svelte.js";
  import { session } from "../lib/session.svelte.js";
  let { projects, compact = false } = $props();
  let covers = $state({});

  // One project at a time, so the page itself never waits.
  $effect(() => {
    const ids = projects.map((p) => p.id).filter((id) => !(id in covers));
    if (!ids.length) return;
    let stop = false;
    (async () => {
      for (const id of ids) {
        if (stop) return;
        const slides = await api(`/projects/${encodeURIComponent(id)}/slides`).catch(() => []);
        covers[id] = slides[0] ? thumbnail(id, slides[0].id) : null;
      }
    })();
    return () => (stop = true);
  });

  const count = (n, one, many) => `${n} ${n === 1 ? one : many}`;
  const me = $derived(session.me?.user?.login);
  function access(p) {
    if (p.owner && p.owner === me) return "Yours";
    // Home's list says the level that holds; the others hold what it
    // follows from.
    const [level, shared] = p.access ? [levelHere(p.access), !p.access.role && !!p.access.shared] : [p.level, p.shared];
    const can = (
      { "read-write": "You can edit", "read-annotate": "You can annotate", "read-only": "View only", private: "Private" }[level] ?? ""
    );
    return shared ? `Shared with you · ${can}` : can;
  }
  const detail = (p) => [p.group && `Group ${p.group?.name ?? p.group}`, p.owner && `owner ${p.owner}`].filter(Boolean).join(", ");
</script>

<ul class={["cards", { compact }]}>
  {#each projects as p (p.id)}
    <li>
      <a class="card" href={href.project(p.id)} title={detail(p) || undefined}>
        {#if covers[p.id]}
          <img class="cover" src={covers[p.id]} alt="" loading="lazy" onerror={() => (covers[p.id] = null)} />
        {:else}
          <span class="cover blank" aria-hidden="true"></span>
        {/if}
        <span class="body">
          <strong class="clamp">{p.name}</strong>
          <span class="muted small">
            {[p.slides !== undefined && count(p.slides, "slide", "slides"), access(p)].filter(Boolean).join(" · ")}
          </span>
          {#if newFrom(p.id).length}<span class="asked small">{newWords(newFrom(p.id))}</span>{/if}
          {#if p.requests}<span class="asked small">{count(p.requests, "person asks", "people ask")} for access</span>{/if}
          {#if p.description}<span class="muted clamp small">{p.description}</span>{/if}
        </span>
      </a>
    </li>
  {/each}
</ul>

<style>
  .asked { color: #6ea8fe; font-weight: 600; }
  .compact { margin-top: 14px; }
  /* A phone shows several of one's own projects at once. */
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) {
    .compact { grid-template-columns: 1fr; gap: 8px; }
    .compact .card { flex-direction: row; align-items: center; gap: 0; }
    .compact .cover { width: 112px; flex: none; aspect-ratio: 4 / 3; }
  }
</style>
