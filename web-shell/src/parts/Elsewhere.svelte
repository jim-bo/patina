<script>
  // How to get a dataset whose slides don't open on this site.
  import { NEEDS, reasons, size } from "../lib/elsewhere.js";
  let { dataset: d } = $props();

  const run = $derived(d.why.includes("xenium") || d.why.includes("visium-hd"));
  const thing = $derived(run ? "run" : "slide");
  const account = $derived(d.why.includes("account"));
  const each = $derived(d.bytes ? size(d.bytes / d.slides) : "");

  let copied = $state(false);
  let byHand = $state(null);
  async function send() {
    const link = location.href;
    if (navigator.share) return navigator.share({ title: d.title, url: link }).catch(() => {});
    try {
      await navigator.clipboard.writeText(link);
      copied = true;
      setTimeout(() => (copied = false), 3000);
    } catch {
      // A page that isn't on HTTPS may not reach the clipboard.
      byHand = link;
    }
  }
</script>

<section class="away" aria-labelledby="needs">
  <h2 id="needs">{NEEDS[d.needs]}</h2>
  <p>These {thing}s don't open on this site.</p>
  <ul>{#each reasons(d) as why (why)}<li>{why}</li>{/each}</ul>
  {#if /^CC(0|-BY)-\d/.test(d.licence)}<p>You may use and show them, with credit to the publisher.</p>{/if}
  {#if d.bytes}
    <p>
      {#if d.needs === "download"}Patina on your computer downloads the {thing}s you choose, about {each} each. All {d.slides.toLocaleString()} take {size(d.bytes)}.
      {:else}Patina on your computer opens them from the publisher, with nothing to download first. A copy of all {d.slides.toLocaleString()} takes {size(d.bytes)}.{/if}
    </p>
  {/if}
  <div class="onphone">
    <p>That needs a computer, so send yourself this page.</p>
    <button class="primary" type="button" onclick={send}>{copied ? "Link copied" : "Send this page"}</button>
    {#if byHand}<p id="byhand" class="muted">Copy this link and send it to yourself, by email for example.</p><p><input readonly aria-label="Link to this page" aria-describedby="byhand" value={byHand} onfocus={(e) => e.currentTarget.select()} /></p>{/if}
  </div>
  <h3>On your computer</h3>
  <ol>
    <li><a href="https://github.com/jim-bo/patina/releases/latest" target="_blank" rel="noopener">Get Patina</a> for Mac or Linux. The Mac asks about it the first time: <a href="/docs/install.html#open-it-the-first-time" target="_blank" rel="noopener">how to open it</a>.</li>
    <li><span class="oncomputer"><a href={`patina://catalog/${d.id}`}>Open this dataset in Patina</a>. If nothing happens, open Patina yourself.{" "}</span>Choose <strong>File &gt; Data catalog…</strong>, search for <code>{d.id}</code> and choose <strong>Open dataset</strong>.</li>
    {#if d.why.includes("aspera")}<li>Choose <strong>Set up Aspera</strong>, which installs IBM's free programs that fetch the files. On a Mac this needs <a href="https://brew.sh" target="_blank" rel="noopener">Homebrew</a> or a recent Ruby. <a href="/docs/reference/catalog.html#datasets-sent-by-aspera" target="_blank" rel="noopener">What it installs</a>. Hospital networks often block Aspera.</li>{/if}
    {#if account}<li>Connect your own account when Patina asks. The publisher wants one, and may ask you to accept its terms.</li>{/if}
    {#if run}<li>Open a run. Patina downloads it, then shows its cells and genes.</li>
    {:else if d.needs === "download"}<li>Tick the slides you want, choose a folder, then <strong>Keep a copy</strong>. They open as they arrive.{#if d.bytes}{" "}With none ticked, Patina gets all {size(d.bytes)}.{/if}</li>
    {:else}<li>Open a slide.</li>{/if}
  </ol>
  {#if !run && d.needs === "download"}<p class="muted">More about <a href="/docs/reference/catalog.html#keep-a-local-copy" target="_blank" rel="noopener">keeping a local copy</a>.</p>{/if}
</section>

<style>
  .away { background: var(--panel); border: 1px solid var(--line); border-radius: 10px; padding: 16px; max-width: 44rem; margin-top: 16px; }
  h2 { margin-top: 0; font-size: 17px; text-transform: none; letter-spacing: 0; color: var(--text); }
  h3 { font-size: 15px; margin: 18px 0 6px; }
  ul, ol { margin: 0 0 12px; padding-left: 22px; }
  li { margin: 6px 0; }
  code { overflow-wrap: anywhere; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .oncomputer { display: none; } }
  .primary { width: 100%; min-height: 44px; }
  input { width: 100%; font-size: 16px; }
</style>
