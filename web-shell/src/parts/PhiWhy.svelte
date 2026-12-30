<script>
  // Why the open slide is marked for patient information (PHI), and where that
  // is decided: the decision sheet is only in the Mac app. It says what kind of
  // thing was found, never the value.
  import { PHI } from "../lib/phi.js";
  import PhiChip from "./PhiChip.svelte";
  let { slide } = $props();
</script>

<section class="phiwhy" aria-label="Patient information (PHI)">
  <h3>Patient information (PHI) <PhiChip standing={slide.phi} /></h3>
  <p class="facts">{PHI[slide.phi]?.says ?? "The slide is tagged for a review of patient information"}.</p>
  {#if slide.phiFound?.length}
    <p class="facts">What the check found, without the values:</p>
    <ul>{#each slide.phiFound as f (f)}<li>{f[0].toUpperCase() + f.slice(1)}</li>{/each}</ul>
  {/if}
  <p class="facts">You can't decide this here. Open the slide in the Mac app: its decision sheet shows each finding beside the slide, and is where the slide is signed off.</p>
</section>

<style>
  .phiwhy { border: 1px solid #e3a008; border-radius: 10px; padding: 10px 12px; margin-bottom: 14px; }
  h3 { margin: 0 0 6px; display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  ul { margin: 4px 0 8px; padding-left: 18px; list-style: disc; font-size: 14px; overflow-wrap: anywhere; }
</style>
