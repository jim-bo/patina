<script>
  // The page: the rail with its places, a header with where you are, then sign-in, the terms of use,
  // Home, the projects, a project's slides, your work, or the viewer. The viewer (and its wasm)
  // downloads in the background from the first screen, mounts on the first
  // visit to a slide and stays mounted, hidden, while you browse.
  import { onMount, untrack } from "svelte";
  import { route, href, go, classicViewer, catalogPage } from "./lib/router.svelte.js";
  import { session, begin, signOut, displayName, publicSite, hasOwn, signInUrl, saysViewOnly, seesBenchmarks } from "./lib/session.svelte.js";
  import { projects, loadProjects, loadCatalogPage } from "./lib/projects.svelte.js";
  import { sharingOn } from "./lib/sharing.svelte.js";
  import logo from "./logo.svg";
  import SignIn from "./pages/SignIn.svelte";
  import Terms from "./pages/Terms.svelte";
  import Catalog from "./pages/Catalog.svelte";
  import Home from "./pages/Home.svelte";
  import Patients from "./pages/Patients.svelte";
  import Projects from "./pages/Projects.svelte";
  import Work from "./pages/Work.svelte";
  import People from "./pages/People.svelte";
  import Project from "./pages/Project.svelte";
  import Tour from "./pages/Tour.svelte";
  import Viewer from "./pages/Viewer.svelte";
  import Rail from "./parts/Rail.svelte";
  import ViewOnly from "./parts/ViewOnly.svelte";
  import Adding from "./parts/Adding.svelte";
  import { isGuide } from "./lib/tour.svelte.js";
  import HuggingFace from "./parts/HuggingFace.svelte";
  import { hf, ownAccounts } from "./lib/huggingface.svelte.js";
  import AgentAsk from "./parts/AgentAsk.svelte";
  import { preloadViewer, viewer } from "./lib/viewer.svelte.js";
  import { bench } from "./lib/benchmarks.svelte.js";
  import { ui } from "./lib/shell.svelte.js";

  let viewerMounted = $state(false);
  let menuOpen = $state(false);

  const ready = $derived(session.stage === "ready");
  // A browser with WebMCP gets it at once: the viewer holds the tools its
  // agent is offered, so without it there would be none before a slide.
  const forAgent = !!document.modelContext && !navigator.connection?.saveData;
  $effect(() => {
    if (ready && (forAgent || route.name === "viewer")) viewerMounted = true;
  });

  // Where an agent went, with the person's leave: the page goes along.
  let went = 0;
  $effect(() => {
    const page = viewer.page;
    const n = page?.agent_went ?? 0;
    if (n === went) return;
    went = n;
    const { project: p, slide: s } = page.place ?? {};
    const same = route.project === p;
    if (page.at === "home") go(href.home());
    else if (page.at === "projects") go(p ? href.project(p) : href.projects());
    else if (page.at === "viewer" && p && s && !(route.name === "viewer" && same && route.slide === s)) go(href.slide(p, s));
  });

  // Projects once signed in (and after the terms, which gate every call),
  // and again where they are listed or one opens that the list lacks: they
  // are made in other places too.
  let asked = false;
  $effect(() => {
    if (!ready) return;
    const [listed, id] = [["home", "projects"].includes(route.name), route.project];
    untrack(() => {
      if (asked && !listed && (!id || catalogPage(id) || isGuide(id) || projects.list.some((p) => p.id === id))) return;
      asked = true;
      loadProjects();
    });
  });
  // The rail takes its room from every page (app.css).
  $effect(() => void document.documentElement.classList.toggle("railed", ready));

  onMount(() => {
    begin();
    // Once the first screen has drawn, even the sign-in page, fetch and
    // compile the viewer in the background so the first slide opens
    // without the wait. The wasm is public; it holds no data.
    const idle = window.requestIdleCallback ?? ((f) => setTimeout(f, 300));
    idle(() => preloadViewer());
  });

  // A page of the data catalog is a project the list does not name.
  $effect(() => {
    const id = route.project;
    if (ready && catalogPage(id)) untrack(() => loadCatalogPage(id)).catch(() => {});
  });

  const benchmarks = $derived(route.name === "benchmarks" && seesBenchmarks());
  // Where Benchmarks isn't open, its address goes Home, as an unknown one does.
  const home = $derived(route.name === "home" || (route.name === "benchmarks" && !benchmarks));
  const project = $derived(projects.list.find((p) => p.id === route.project));
  const closeMenu = (e) => {
    if (!e.target.closest?.(".account")) menuOpen = false;
  };
  // Back, or a phone's Back key, takes what lies over the page away with it,
  // as Cancel would (rule DLG-1 in docs/design.md).
  function closeTop() {
    menuOpen = ui.palette = false;
    for (const dialog of document.querySelectorAll("dialog[open]")) dialog.close();
  }
</script>

<svelte:window onclick={closeMenu} onpopstate={closeTop} />

<header class="top" hidden={ready && route.name === "viewer"}>
  <a class="brand" href={publicSite() ? "/" : href.home()} title={publicSite() ? "Patina's front page" : "Home"}><img src={logo} alt="Patina" width="81" height="22"></a>
  {#if ready}
    <nav class="crumbs" aria-label="Breadcrumb">
      {#if home || route.name === "work"}
        <span aria-current="page">{home ? "Home" : "Work"}</span>
      {:else if benchmarks}
        <a href={href.bench()} aria-current={route.bench.task ? undefined : "page"}>Benchmarks</a>
        {#if route.bench.task}
          <span aria-hidden="true">/</span>
          <span aria-current="page">{bench.title}</span>
        {/if}
      {:else if route.name === "people"}
        <a href={href.group()} aria-current={route.group == null ? "page" : undefined}>People and groups</a>
      {:else if route.name === "catalog"}
        <a href={href.catalog()} aria-current={route.dataset ? undefined : "page"}>Data catalog</a>
        {#if route.dataset}
          <span aria-hidden="true">/</span>
          <span aria-current="page">{route.dataset}</span>
        {/if}
      {:else}
        <a href={href.projects()} aria-current={route.name === "projects" ? "page" : undefined}>Projects</a>
      {/if}
      {#if route.name === "patients"}
        <span aria-hidden="true">/</span>
        <span aria-current="page">Patients in all projects</span>
      {/if}
      {#if route.project}
        <span aria-hidden="true">/</span>
        <a href={href.project(route.project)} aria-current={route.name === "project" && !route.patient ? "page" : undefined}>
          {project?.name ?? "Project"}
        </a>
      {/if}
      {#if route.patient}
        <span aria-hidden="true">/</span>
        <span aria-current="page">{route.patient}</span>
      {/if}
      {#if route.slide || route.scan}
        <span aria-hidden="true">/</span>
        <span aria-current="page" id="crumb-slide">{route.slide ? "Slide" : "Scan"}</span>
      {/if}
    </nav>
  {/if}
  <span class="spacer"></span>
  {#if ready && saysViewOnly()}<div class="onphone"><ViewOnly /></div>{/if}
  {#if session.me}
    <div class="account">
      <button class="ghost" aria-label="Account: {displayName()}" aria-haspopup="menu" aria-expanded={menuOpen} onclick={() => (menuOpen = !menuOpen)}>
        <span class="me">{displayName()}</span><span class="avatar" aria-hidden="true">{displayName().slice(0, 1).toUpperCase()}</span>
      </button>
      {#if menuOpen}
        <ul class="menu" role="menu">
          <li class="whose" role="none">{displayName()}</li>
          {#if session.me.terms}
            <li role="none"><a role="menuitem" href="/terms" target="_blank" rel="noopener">{session.me.terms.title}</a></li>
          {/if}
          {#if ownAccounts()}
            <li role="none"><button role="menuitem" onclick={() => { menuOpen = false; hf.asked = true; }}>Hugging Face account…</button></li>
          {/if}
          {#if sharingOn()}<li role="none"><a role="menuitem" href={href.group()} onclick={() => (menuOpen = false)}>People and groups</a></li>{/if}
          <li role="none"><a role="menuitem" href={classicViewer()}>Classic web viewer</a></li>
          <li role="none"><button role="menuitem" onclick={signOut}>Sign out</button></li>
        </ul>
      {/if}
    </div>
  {:else if signInUrl()}
    <a class="button" href={signInUrl()}>Sign in</a>
  {/if}
</header>

{#if ready}<Rail />{/if}

{#if projects.error || session.stage === "failed"}
  <p class="error page" role="alert">{projects.error || session.error}</p>
{:else if session.stage === "loading"}
  <p class="muted page" role="status">Signing in…</p>
{:else if session.stage === "sign-in"}
  <SignIn />
{:else if session.stage === "terms"}
  <Terms />
{:else if home}
  <Home projects={projects.list.filter((p) => !catalogPage(p.id))} />
{:else if route.name === "catalog"}
  <Catalog />
{:else if route.name === "projects"}
  <Projects projects={projects.list.filter((p) => !catalogPage(p.id))} />
{:else if route.name === "patients"}
  <Patients />
{:else if route.name === "work"}
  <Work />
{:else if benchmarks}
  <!-- Its pictures and scores download when someone comes here. -->
  {#await import("./pages/Benchmarks.svelte")}
    <p class="muted page" role="status">Loading the results…</p>
  {:then { default: Benchmarks }}
    <Benchmarks />
  {:catch}
    <p class="error page" role="alert">The results didn’t load. Reload the page to try again.</p>
  {/await}
{:else if route.name === "people"}
  <People />
{:else if route.name === "tour"}
  <Tour />
{:else if route.name === "project"}
  <Project id={route.project} {project} />
{/if}

{#if ready && hf.asked}<HuggingFace />{/if}

{#if ready && hasOwn()}<Adding over={route.name === "viewer"} />{/if}

{#if viewerMounted}
  <div class="viewer-host" hidden={!ready || route.name !== "viewer"}>
    <Viewer projects={projects.list} {forAgent} />
  </div>
  <AgentAsk />
{/if}
