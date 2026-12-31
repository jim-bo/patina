<script>
  // Who can open a project and why, sharing it with people and groups,
  // answering who asked, and the link to it.
  import { href } from "../lib/router.svelte.js";
  import { sharing, loadSharing, share, unshare, LEVELS, can, above, nameOf, me } from "../lib/sharing.svelte.js";
  import { independent, loadReading, reading, setReading } from "../lib/reading.svelte.js";
  import Dialog from "./Dialog.svelte";
  import Face from "./Face.svelte";
  import FindPeople from "./FindPeople.svelte";
  import Icon from "./Icon.svelte";
  /// `view`: over a slide, the link leads to what is on screen.
  let { project, view = false, onclose } = $props();
  // svelte-ignore state_referenced_locally
  loadSharing(project.id);
  // svelte-ignore state_referenced_locally
  loadReading(project.id);
  const now = $derived(sharing.project === project.id ? sharing.now : null);

  let dialog;
  let picked = $state(null);
  let level = $state("read-annotate");
  /// What was asked for is given to view, unless another is chosen.
  let given = $state({});
  let busy = $state(false);
  let error = $state(null);
  /// What just happened: { text, undo }.
  let said = $state(null);

  const who = (s) => (s.user ? { user: s.user.login } : { group: s.group });
  const named = (s) => (s.user ? nameOf(s.user) : `the group ${s.group}`);
  const does = (l) => can(l).toLowerCase();
  // Members have what their group's level gives, so only more is offered.
  const inGroup = (s) => (s.user ? now.members.some((m) => m.login === s.user.login) : s.group === now.group.name);
  const choices = $derived(picked && inGroup(picked) ? above(now.group.level) : LEVELS);
  $effect(() => {
    if (choices.length && !choices.some(([l]) => l === level)) level = choices[0][0];
  });
  /// Whom it can't be shared with, and why.
  const pointless = $derived.by(() => {
    if (!picked) return null;
    const role = picked.user && now.members.find((m) => m.login === picked.user.login)?.role;
    if (picked.user?.login === now.owner.login) return `${nameOf(picked.user)} owns this project.`;
    if (role === "owner") return `${nameOf(picked.user)} can do everything here already, as an owner of the group ${now.group.name}.`;
    return choices.length ? null : `Everyone in ${now.group.name} can edit this project already.`;
  });

  async function change(text, act, undo = null) {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await act();
      said = { text, undo };
      return true;
    } catch (e) {
      said = null;
      error = e.message;
    } finally {
      busy = false;
    }
  }
  const back = (s) => () => change("Put back as it was", () => (s ? share(project.id, who(s), s.level) : null));
  const undoNew = (w, name) => () => change(`No longer shared with ${name}`, () => unshare(project.id, w));
  async function add() {
    const had = now.shares.find((s) => JSON.stringify(who(s)) === JSON.stringify(who(picked)));
    const [w, name] = [who(picked), named(picked)];
    if (await change(`Shared: ${name} ${does(level)}`, () => share(project.id, w, level), had ? back({ ...had }) : undoNew(w, name))) picked = null;
  }
  function set(s, to) {
    const was = { ...s };
    if (to === "") return change(`No longer shared with ${named(s)}`, () => unshare(project.id, who(s)), back(was));
    return change(`${named(s)} ${does(to)}`, () => share(project.id, who(s), to), back(was));
  }
  const give = (r) => change(`Shared: ${nameOf(r.user)} ${does(given[r.user.login] ?? "read-only")}`, () => share(project.id, { user: r.user.login }, given[r.user.login] ?? "read-only"), undoNew({ user: r.user.login }, nameOf(r.user)));
  const decline = (r) => change(`Turned down ${nameOf(r.user)}. They can ask again.`, () => unshare(project.id, { user: r.user.login }));
  let sure = $state(false);
  async function leave() {
    if (await change("", () => unshare(project.id, { user: me() }))) {
      dialog?.close();
      location.hash = href.home();
    }
  }

  // Turning it off shows everyone everything, which can't be undone.
  const alone = $derived(independent(project.id));
  let ending = $state(false);
  async function readAlone(on) {
    if (await change(on ? "Read independently from now on" : "Everyone sees each other's outlines and notes again", () => setReading(project.id, on))) ending = false;
  }

  let copied = $state(false);
  let byHand = $state(null);
  async function copy() {
    const link = view ? location.href : `${location.origin}${location.pathname}${href.project(project.id)}`;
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

<Dialog bind:this={dialog} title="Share {project.name}" cancel="Close" {onclose}>
  {#if !now}
    {#if sharing.error}<p class="error" role="alert">{sharing.error}</p>{:else}<p class="muted" role="status">Loading…</p>{/if}
  {:else}
    {#if now.may_share}
      {#if picked}
        <div class="row new">
          {#if picked.user}<Face person={picked.user} />{:else}<span class="many"><Icon name="people" size={18} /></span>{/if}
          <span class="grow">{picked.user ? nameOf(picked.user) : picked.group}</span>
          {#if !pointless}
            <select aria-label="What {named(picked)} may do" bind:value={level}>{#each choices as [l, n] (l)}<option value={l}>{n}</option>{/each}</select>
            <button type="button" class="primary" disabled={busy} onclick={add}>Share</button>
          {/if}
          <button type="button" class="ghost" onclick={() => (picked = null)}>Cancel</button>
        </div>
        {#if pointless}<p class="muted">{pointless}</p>{/if}
      {:else}
        <FindPeople label={now.sharing === "anyone" ? "Add a person or a group" : `Add someone from the group ${now.group.name}`} what={{ project: project.id }} without={[now.owner.login, ...now.shares.filter((s) => s.user).map((s) => s.user.login)]}
          none={now.sharing === "anyone" ? "Nobody by that name has an account here. An administrator makes accounts." : `Nobody by that name is in ${now.group.name}. On this server a project is shared only inside its group.`} onpick={(p) => { picked = p; level = "read-annotate"; error = null; }} />
      {/if}
    {:else}<p class="muted">{now.why_not}</p>{/if}

    {#if now.requests.length}
      <h3>Asked for access</h3>
      <ul>
        {#each now.requests as r (r.user.login)}
          <li class="row">
            <Face person={r.user} /><span class="grow">{nameOf(r.user)}<small class="muted">{r.user.login}</small></span>
            <select aria-label="What {nameOf(r.user)} may do" value={given[r.user.login] ?? "read-only"} onchange={(e) => (given[r.user.login] = e.currentTarget.value)}>{#each LEVELS as [l, n] (l)}<option value={l}>{n}</option>{/each}</select>
            <button type="button" class="primary" disabled={busy} onclick={() => give(r)}>Share</button>
            <button type="button" disabled={busy} onclick={() => decline(r)}>Turn down</button>
          </li>
        {/each}
      </ul>
    {/if}

    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if said?.text}<p class="row done" role="status"><span class="grow">{said.text}</span>{#if said.undo}<button type="button" disabled={busy} onclick={said.undo}>Undo</button>{/if}</p>{/if}

    <h3>Who can open it</h3>
    <ul>
      <li class="row"><Face person={now.owner} /><span class="grow">{nameOf(now.owner)}{now.owner.login === me() ? " (you)" : ""}</span><span class="muted">Owner</span></li>
      {#each now.shares as s (s.user?.login ?? `group ${s.group}`)}
        <li class="row">
          {#if s.user}<Face person={s.user} />{:else}<span class="many"><Icon name="people" size={18} /></span>{/if}
          <span class="grow">{s.user ? nameOf(s.user) : `Everyone in ${s.group}`}{s.user?.login === me() ? " (you)" : ""}
            {#if s.paused}<small class="muted">Can't open it: this server keeps projects inside their group</small>{/if}</span>
          {#if now.may_share}
            <select aria-label="What {named(s)} may do" value={s.level} disabled={busy} onchange={(e) => { const el = e.currentTarget; set(s, el.value).then((ok) => ok || (el.value = s.level)); }}>
              {#each LEVELS as [l, n] (l)}<option value={l}>{n}</option>{/each}
              <option value="">Stop sharing</option>
            </select>
          {:else if s.user?.login === me()}
            {#if sure}<span>Leave it? Only its owner can let you back in.</span><button type="button" onclick={leave}>Leave project</button><button type="button" onclick={() => (sure = false)}>Stay</button>
            {:else}<span class="muted">{can(s.level)}</span><button type="button" class="ghost" onclick={() => (sure = true)}>Leave</button>{/if}
          {:else}<span class="muted">{can(s.level)}</span>{/if}
        </li>
      {/each}
      <li class="row">
        <span class="many"><Icon name="people" size={18} /></span>
        <span class="grow">{now.group.level === "private" ? `Owners of the group ${now.group.name}` : `The group ${now.group.name}`}
          <small class="muted">{now.group.level === "private" ? "Other members can't, unless it is shared with them" : `${now.group_size} ${now.group_size === 1 ? "person" : "people"}`}{#if now.members.length}. <a href={href.group(now.group.id)} onclick={() => dialog?.close()}>See who</a>{/if}</small></span>
        <span class="muted">{now.group.level === "private" ? "Can edit" : can(now.group.level)}</span>
      </li>
    </ul>
    {#if reading.now?.may_change && reading.project === project.id}
      <h3>Independent reading</h3>
      {#if ending}
        <p>Show everyone's outlines and notes to everyone? Who has finished which slide is forgotten. This can't be undone.</p>
        <p class="row"><button type="button" disabled={busy} onclick={() => readAlone(false)}>Turn it off</button><button type="button" onclick={() => (ending = false)}>Keep it on</button></p>
      {:else}
        <label class="row alone"><input type="checkbox" checked={alone} disabled={busy} onclick={(e) => { e.preventDefault(); alone ? (ending = true) : readAlone(true); }} /> <span class="grow">People annotate without seeing each other's work<small class="muted">On each slide, others' outlines and notes appear once you have both finished it. What is there now stays visible. People who can only view see everything.</small></span></label>
      {/if}
    {/if}
    <p class="muted small">The administrators of this server can open every project.</p>
  {/if}

  <div class="link">
    <button type="button" onclick={copy}><Icon name="link" size={16} /> {copied ? "Copied" : view ? "Copy link to this view" : "Copy link"}</button>
    <span class="muted small" role="status">{copied ? "The link is copied." : "It opens only for the people above."}</span>
    {#if byHand}<label class="wide">Copy it from here<input readonly value={byHand} onfocus={(e) => e.currentTarget.select()} /></label>{/if}
  </div>
</Dialog>

<style>
  h3 { margin: 18px 0 4px; font-size: 14px; }
  ul { list-style: none; margin: 0; padding: 0; }
  .row { display: flex; align-items: center; flex-wrap: wrap; gap: 8px 10px; min-height: 44px; margin: 0; padding: 4px 0; }
  .row > .grow { flex: 1 1 100px; overflow-wrap: anywhere; }
  /* Over a slide too, where a select fills its row and buttons are bare. */
  .row > select { flex: none; width: auto; }
  .row > button, .link button { border: 1px solid var(--line); }
  .row small { display: block; }
  .alone { flex-flow: row nowrap; color: inherit; }
  .alone input { flex: none; width: auto; }
  .many { width: 28px; display: grid; place-items: center; color: var(--muted); flex: none; }
  .new, .done { background: var(--raised); border-radius: 8px; padding: 6px 10px; }
  .link { display: flex; align-items: center; flex-wrap: wrap; gap: 8px 12px; margin-top: 14px; padding-top: 14px; border-top: 1px solid var(--line); }
  .link button { display: inline-flex; align-items: center; gap: 6px; }
  .link > span { flex: 1 1 160px; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { button { min-height: 44px; } }
</style>
