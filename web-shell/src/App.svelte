<script>
  // The page: a header with where you are, then Home, a project's slides,
  // or the viewer. The viewer (and its wasm) mounts on the first visit to
  // a slide and stays mounted, hidden, while you browse.
  import { onMount } from "svelte";
  import { api, takeSignInCode, goToSignIn, SignInNeeded } from "./lib/api.js";
  import { route, href } from "./lib/router.svelte.js";
  import Home from "./pages/Home.svelte";
  import Project from "./pages/Project.svelte";
  import Viewer from "./pages/Viewer.svelte";
  import { preloadViewer } from "./lib/viewer.svelte.js";

  let me = $state(null);
  let projects = $state([]);
  let failed = $state(null);
  let viewerMounted = $state(false);

  $effect(() => {
    if (route.name === "viewer") viewerMounted = true;
  });

  onMount(async () => {
    try {
      await takeSignInCode();
      me = await api("/me");
      projects = await api("/projects");
      // Once the page has drawn, fetch and compile the viewer in the
      // background so the first slide opens without the wait.
      const idle = window.requestIdleCallback ?? ((f) => setTimeout(f, 300));
      idle(() => preloadViewer());
    } catch (e) {
      if (e instanceof SignInNeeded) goToSignIn();
      else failed = String(e.message || e);
    }
  });

  const project = $derived(projects.find((p) => p.id === route.project));
</script>

<header class="top">
  <a class="brand" href={href.home()}>Patina</a>
  <nav class="crumbs" aria-label="Breadcrumb">
    <a href={href.home()} aria-current={route.name === "home" ? "page" : undefined}>Home</a>
    {#if route.project}
      <span aria-hidden="true">/</span>
      <a href={href.project(route.project)} aria-current={route.name === "project" ? "page" : undefined}>
        {project?.name ?? "Project"}
      </a>
    {/if}
    {#if route.slide}
      <span aria-hidden="true">/</span>
      <span aria-current="page" id="crumb-slide">Slide</span>
    {/if}
  </nav>
  <span class="spacer"></span>
  {#if me}<span class="me">{me.name || me.login}</span>{/if}
</header>

{#if failed}
  <p class="error" role="alert">{failed}</p>
{:else if !me}
  <p class="muted page" role="status">Signing in…</p>
{:else if route.name === "home"}
  <Home {projects} />
{:else if route.name === "project"}
  <Project id={route.project} {project} />
{/if}

{#if viewerMounted}
  <div class="viewer-host" hidden={route.name !== "viewer"}>
    <Viewer {projects} />
  </div>
{/if}
