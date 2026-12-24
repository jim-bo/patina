<script>
  // The page: a header with where you are, then sign-in, the terms of use,
  // Home, a project's slides, or the viewer. The viewer (and its wasm)
  // downloads in the background from the first screen, mounts on the first
  // visit to a slide and stays mounted, hidden, while you browse.
  import { onMount } from "svelte";
  import { api } from "./lib/api.js";
  import { route, href, go, classicViewer, catalogPage } from "./lib/router.svelte.js";
  import { session, begin, signOut, displayName, viewOnly } from "./lib/session.svelte.js";
  import logo from "./logo.svg";
  import SignIn from "./pages/SignIn.svelte";
  import Terms from "./pages/Terms.svelte";
  import Catalog from "./pages/Catalog.svelte";
  import Home from "./pages/Home.svelte";
  import Project from "./pages/Project.svelte";
  import Viewer from "./pages/Viewer.svelte";
  import AgentAsk from "./parts/AgentAsk.svelte";
  import { preloadViewer, viewer } from "./lib/viewer.svelte.js";

  let projects = $state([]);
  let failed = $state(null);
  let viewerMounted = $state(false);
  let menuOpen = $state(false);

  const ready = $derived(session.stage === "ready");
  $effect(() => {
    if (ready && route.name === "viewer") viewerMounted = true;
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
    else if (page.at === "projects") go(p ? href.project(p) : href.home());
    else if (page.at === "viewer" && p && s && !(route.name === "viewer" && same && route.slide === s)) go(href.slide(p, s));
  });

  // Projects once signed in (and after the terms, which gate every call).
  $effect(() => {
    if (!ready) return;
    api("/projects")
      .then((p) => (projects = p))
      .catch((e) => (failed = String(e.message || e)));
  });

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
    if (!ready || !catalogPage(id) || projects.some((p) => p.id === id)) return;
    api(`/projects/${encodeURIComponent(id)}`)
      .then((p) => (projects = [...projects.filter((q) => q.id !== id), p]))
      .catch(() => {});
  });

  const project = $derived(projects.find((p) => p.id === route.project));
  const closeMenu = (e) => {
    if (!e.target.closest?.(".account")) menuOpen = false;
  };
</script>

<svelte:window onclick={closeMenu} />

<header class="top" hidden={ready && route.name === "viewer"}>
  <a class="brand" href={viewOnly() ? "/" : href.home()} title={viewOnly() ? "Patina's front page" : "Home"}><img src={logo} alt="Patina" width="81" height="22"></a>
  {#if ready}
    <nav class="crumbs" aria-label="Breadcrumb">
      <a href={href.home()} aria-current={route.name === "home" ? "page" : undefined}>Home</a>
      {#if route.name === "catalog"}
        <span aria-hidden="true">/</span>
        <a href={href.catalog()} aria-current={route.dataset ? undefined : "page"}>Data catalog</a>
        {#if route.dataset}
          <span aria-hidden="true">/</span>
          <span aria-current="page">{route.dataset}</span>
        {/if}
      {/if}
      {#if route.project}
        <span aria-hidden="true">/</span>
        <a href={href.project(route.project)} aria-current={route.name === "project" ? "page" : undefined}>
          {project?.name ?? "Project"}
        </a>
      {/if}
      {#if route.slide || route.scan}
        <span aria-hidden="true">/</span>
        <span aria-current="page" id="crumb-slide">{route.slide ? "Slide" : "Scan"}</span>
      {/if}
    </nav>
  {/if}
  <span class="spacer"></span>
  {#if session.me}
    <div class="account">
      <button class="ghost" aria-haspopup="menu" aria-expanded={menuOpen} onclick={() => (menuOpen = !menuOpen)}>
        <span class="me">{displayName()}</span><span class="avatar" aria-hidden="true">{displayName().slice(0, 1).toUpperCase()}</span>
      </button>
      {#if menuOpen}
        <ul class="menu" role="menu">
          {#if session.me.terms}
            <li role="none"><a role="menuitem" href="/terms" target="_blank" rel="noopener">{session.me.terms.title}</a></li>
          {/if}
          <li role="none"><a role="menuitem" href={classicViewer()}>Classic web viewer</a></li>
          <li role="none"><button role="menuitem" onclick={signOut}>Sign out</button></li>
        </ul>
      {/if}
    </div>
  {/if}
</header>

{#if failed || session.stage === "failed"}
  <p class="error page" role="alert">{failed || session.error}</p>
{:else if session.stage === "loading"}
  <p class="muted page" role="status">Signing in…</p>
{:else if session.stage === "sign-in"}
  <SignIn />
{:else if session.stage === "terms"}
  <Terms />
{:else if route.name === "home"}
  <Home projects={projects.filter((p) => !catalogPage(p.id))} />
{:else if route.name === "catalog"}
  <Catalog />
{:else if route.name === "project"}
  <Project id={route.project} {project} />
{/if}

{#if viewerMounted}
  <div class="viewer-host" hidden={!ready || route.name !== "viewer"}>
    <Viewer {projects} />
  </div>
  <AgentAsk />
{/if}
