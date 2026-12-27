<script>
  // The person's groups, and who is in one. Its owners add and remove
  // people here.
  import { route, href } from "../lib/router.svelte.js";
  import { refreshMe } from "../lib/session.svelte.js";
  import { readGroups, readMembers, setMember, dropMember, roleIn, isAdmin, me, nameOf, MEMBERS_CAN } from "../lib/sharing.svelte.js";
  import Face from "../parts/Face.svelte";
  import FindPeople from "../parts/FindPeople.svelte";
  import Icon from "../parts/Icon.svelte";

  let groups = $state(null);
  let members = $state(null);
  let error = $state(null);
  let busy = $state(false);
  let said = $state(null);
  const group = $derived(groups?.find((g) => g.id === route.group));
  const mayManage = $derived(!!group && (isAdmin() || members?.find((m) => m.login === me())?.role === "owner"));
  const owners = $derived((members ?? []).filter((m) => m.role === "owner").length);

  readGroups().then((g) => (groups = g)).catch((e) => (error = e.message));
  $effect(() => {
    const id = route.group;
    members = said = null;
    if (id == null) return;
    let old = false;
    readMembers(id).then((m) => old || (members = m)).catch((e) => old || e.status === 404 || (error = e.message));
    return () => (old = true);
  });

  async function change(text, act, undo) {
    if (busy) return;
    busy = true;
    error = null;
    const id = route.group;
    try {
      await act(id);
      said = { text, undo };
    } catch (e) {
      said = null;
      error = e.message;
    } finally {
      busy = false;
      if (route.group === id) members = await readMembers(id).catch(() => members);
      refreshMe();
    }
  }
  const put = (m) => (id) => setMember(id, m.login, m.role);
  const add = (p) => change(`Added ${nameOf(p)}`, (id) => setMember(id, p.login, "member"), () => change(`Removed ${nameOf(p)}`, (id) => dropMember(id, p.login)));
  const remove = (m) => change(`Removed ${nameOf(m)}`, (id) => dropMember(id, m.login), () => change(`Added ${nameOf(m)} again`, put(m)));
  const setRole = (m, role) => change(`${nameOf(m)} is now ${role === "owner" ? "an owner" : "a member"}`, (id) => setMember(id, m.login, role), () => change("Put back as it was", put(m)));
  /// Why this person's role stays, if it does.
  function fixed(m) {
    if (m.role === "owner" && owners === 1) return "A group needs an owner: make someone else one first";
    if (m.login === me() && !isAdmin()) return "Another owner can change this for you";
    return null;
  }
</script>

<main class="page">
  {#if route.group == null}
    <h1>People and groups</h1>
    <p class="muted">Every project belongs to a group, which decides who can open it. A project can also be shared with people outside its group.</p>
    {#if groups?.length}
      <ul class="rows">
        {#each groups as g (g.id)}
          <li><a class="grow" href={href.group(g.id)}><strong>{g.name}</strong></a><span class="muted">{roleIn(g.id) === "owner" ? "You are an owner. " : ""}{MEMBERS_CAN[g.level]}</span></li>
        {/each}
      </ul>
    {:else if groups}<p>You aren't in a group yet. An administrator of this server can add you to one.</p>
    {:else if !error}<p class="muted" role="status">Loading…</p>{/if}
  {:else if groups && !group}
    <h1>This group isn't here</h1>
    <p role="alert">It may have another address, or you aren't in it.</p>
    <p><a class="button primary" href={href.group()}>People and groups</a></p>
  {:else}
    <h1>{group?.name ?? "Group"}</h1>
    {#if group}<p class="muted">{group.description}{group.description ? " " : ""}{MEMBERS_CAN[group.level]}{" "}Owners can do everything in all of the group's projects.</p>{/if}
    {#if mayManage}
      <div class="add"><FindPeople label="Add someone to {group.name}" what={{ group: group.id }} without={(members ?? []).map((m) => m.login)} none="Nobody by that name has an account here. An administrator makes accounts." onpick={(p) => p.user && add(p.user)} /></div>
    {/if}
    {#if said}<p class="done" role="status"><span class="grow">{said.text}</span>{#if said.undo}<button disabled={busy} onclick={said.undo}>Undo</button>{/if}</p>{/if}
    {#if members}
      <h2>{members.length} {members.length === 1 ? "person" : "people"}</h2>
      <ul class="rows people">
        {#each members as m (m.login)}
          <li>
            <Face person={m} /><span class="grow">{nameOf(m)}{m.login === me() ? " (you)" : ""}{#if nameOf(m) !== m.login}<small class="muted">{m.login}</small>{/if}</span>
            {#if mayManage}
              <select aria-label="Role of {nameOf(m)}" value={m.role} disabled={busy || !!fixed(m)} title={fixed(m)} onchange={(e) => setRole(m, e.currentTarget.value)}><option value="member">Member</option><option value="owner">Owner</option></select>
              <button class="ghost" aria-label="Remove {nameOf(m)}" disabled={busy || !!fixed(m)} title={fixed(m) ?? `Remove from ${group.name}`} onclick={() => remove(m)}><Icon name="close" size={16} /></button>
            {:else}<span class="muted">{m.role === "owner" ? "Owner" : "Member"}</span>{/if}
          </li>
        {/each}
      </ul>
    {:else if !error}<p class="muted" role="status">Loading…</p>{/if}
    <p><a href={href.group()}>All groups</a></p>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</main>

<style>
  .add { max-width: 460px; margin: 16px 0; }
  .people { max-width: 640px; }
  .people li { align-items: center; flex-wrap: nowrap; min-height: 48px; }
  .people small { display: block; }
  .people button:disabled { cursor: default; opacity: 0.4; }
  .done { display: flex; align-items: center; gap: 12px; max-width: 640px; background: var(--raised); border-radius: 8px; padding: 6px 12px; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { button, select { min-height: 44px; min-width: 44px; } }
</style>
