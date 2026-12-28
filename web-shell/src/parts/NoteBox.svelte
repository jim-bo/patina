<script>
  // Writing a note or a reply. Typing @ offers the people who can open the
  // project; who is picked gets the note in their Work.
  import { flushSync } from "svelte";
  import { faces, loadSharing, me, nameOf, sharing, sharingOn } from "../lib/sharing.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import Face from "./Face.svelte";
  /// `onsend(text, logins)` resolves to whether it was sent.
  let { label, placeholder, send, about = "", ready = true, oncancel, onsend } = $props();
  const id = $props.id();
  let text = $state("");
  let box = $state(null);
  let asked = $state(null); // what follows the @ at the cursor
  let at = $state(0); // the person the arrow keys are on
  let sending = $state(false);

  $effect(() => {
    if (sharingOn() && route.project && sharing.project !== route.project) loadSharing(route.project);
  });
  const people = $derived(sharing.project === route.project ? faces(sharing.now).filter((p) => p.login !== me()) : []);
  const fits = (p, q) => [p.login, nameOf(p), ...nameOf(p).split(/\s+/)].some((w) => w.toLowerCase().startsWith(q));
  const offered = $derived(asked === null ? [] : people.filter((p) => fits(p, asked.toLowerCase())).slice(0, 6));

  function look() {
    const before = text.slice(0, box.selectionStart);
    asked = before.match(/(?:^|[\s(])@([^@\n]{0,40})$/)?.[1] ?? null;
    at = 0;
  }
  function pick(p) {
    const cursor = box.selectionStart;
    const start = text.lastIndexOf("@", cursor - 1);
    const put = `@${nameOf(p)} `;
    // At once, or letters typed meanwhile land on the wrong side of the
    // cursor.
    flushSync(() => {
      text = text.slice(0, start) + put + text.slice(cursor);
      asked = null;
    });
    // Svelte leaves a box alone that is being typed in, if this lands in the
    // same step as the last letter.
    box.value = text;
    box.focus();
    box.setSelectionRange(start + put.length, start + put.length);
  }
  function key(e) {
    if (offered.length) {
      const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
      if (step) at = (at + step + offered.length) % offered.length;
      else if (e.key === "Enter" || e.key === "Tab") pick(offered[at]);
      else if (e.key === "Escape") asked = null;
      else return;
      e.preventDefault();
      e.stopPropagation();
    } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      go();
    }
  }
  const may = $derived(!!text.trim() && ready && !sending);
  /// Whose name is still in the text: the longest first, so that "@Ann Lee"
  /// is not also "@Ann".
  function mentioned() {
    let rest = text;
    const out = [];
    for (const p of [...people].sort((a, b) => nameOf(b).length - nameOf(a).length)) {
      if (!rest.includes(`@${nameOf(p)}`)) continue;
      out.push(p.login);
      rest = rest.replaceAll(`@${nameOf(p)}`, "");
    }
    return out;
  }
  async function go() {
    if (!may) return;
    sending = true;
    if (await onsend(text.trim(), mentioned())) text = "";
    sending = false;
  }
</script>

<form class="write" onsubmit={(e) => { e.preventDefault(); go(); }}>
  <textarea bind:this={box} bind:value={text} aria-label={label} placeholder={people.length ? `${placeholder}, @ to mention someone` : placeholder} rows="2"
    aria-controls={offered.length ? `${id}-who` : undefined} aria-activedescendant={offered.length ? `${id}-${at}` : undefined}
    oninput={look} onclick={look} onkeydown={key} onblur={() => (asked = null)}></textarea>
  {#if offered.length}
    <ul id="{id}-who" class="who-list" role="listbox" aria-label="People to mention">
      {#each offered as p, i (p.login)}
        <!-- Pressing it must not take the cursor out of the text. -->
        <li id="{id}-{i}" role="option" aria-selected={i === at} onpointerdown={(e) => e.preventDefault()} onclick={() => pick(p)} onkeydown={() => {}}><Face person={p} size={24} /><span>{nameOf(p)}</span></li>
      {/each}
    </ul>
  {/if}
  <div class="line">
    <small class="facts grow">{about}</small>
    {#if oncancel}<button type="button" class="quiet" onclick={oncancel}>Cancel</button>{/if}
    <button class="solid" aria-disabled={!may}>{send}</button>
  </div>
</form>

<style>
  .write { display: grid; gap: 6px; }
  .who-list { list-style: none; margin: 0; padding: 4px; display: grid; gap: 0; border: 1px solid var(--line); border-radius: 8px; background: var(--raise); }
  li { display: flex; align-items: center; gap: 8px; min-height: 36px; padding: 2px 8px; border-radius: 6px; cursor: pointer; overflow-wrap: anywhere; }
  li[aria-selected="true"], li:hover { background: #393e46; }
  @media (pointer: coarse) { li { min-height: 44px; } }
</style>
