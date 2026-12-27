<script>
  // Notes on this slide. A person writes theirs here, about the selected
  // annotations or the part in view. Below, everyone's: also what an agent
  // reading it through Patina's MCP tools said and found, live. Findings are
  // the person's to accept, reject, put in their own words or make into an
  // annotation; questions wait for their answer; a running agent can be
  // paused or stopped. Anyone can reply, mention someone and resolve a note,
  // which folds it away. The same commands as the app's Notes panel.
  import { tick, untrack } from "svelte";
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, keys, selectedIds } from "../lib/shell.svelte.js";
  import { viewOnly } from "../lib/session.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import { isNew, visit } from "../lib/news.svelte.js";
  import Face from "./Face.svelte";
  import NoteBox from "./NoteBox.svelte";

  let data = $state(null);
  let amending = $state(null); // [id, text]
  let drafts = $state({});
  const notesKey = $derived(`${keys.slide}|${viewer.page?.slide?.notes_rev ?? 0}`);
  $effect(() => {
    notesKey;
    run("notes.list", {})
      .then((d) => (data = d))
      .catch(() => (data = null));
  });

  const byId = $derived(Object.fromEntries((data?.notes ?? []).map((n) => [n.id, n])));
  const sessions = $derived(
    (data?.sessions ?? [])
      .map((s) => ({ ...s, notes: (data?.notes ?? []).filter((n) => n.session === s.id && !n.reply_to) }))
      .filter((s) => s.notes.length || (s.status === "live" && s.source !== "person")),
  );
  const KIND = { finding: "Finding", question: "Question for you", summary: "Summary", observation: "Observation", reply: "Reply" };
  const TIME = { hour: "numeric", minute: "2-digit" };
  /// The time, with the day unless it is today.
  function clock(t) {
    if (!t) return "";
    const d = new Date(t);
    return d.toDateString() === new Date().toDateString() ? d.toLocaleTimeString(undefined, TIME) : d.toLocaleString(undefined, { month: "short", day: "numeric", ...TIME });
  }
  const fresh = (n) => isNew(n.created, n.user);
  const news = $derived((data?.notes ?? []).filter((n) => n.kind !== "narration" && fresh(n)).length);
  /// The text in pieces, with the names of who it mentions apart.
  function pieces(n) {
    let out = [n.text];
    for (const m of n.mentions ?? []) {
      const name = `@${m.name}`;
      out = out.flatMap((p) => (typeof p !== "string" ? [p] : p.split(name).flatMap((t, i) => (i ? [{ name }, t] : [t]))));
    }
    return out;
  }

  /// Where an anchor is, as [x0, y0, x1, y1].
  function rect(a) {
    if (!a) return null;
    if (a.rect) return a.rect;
    if (a.at) return [a.at[0] - 200, a.at[1] - 200, a.at[0] + 200, a.at[1] + 200];
    if (a.points?.length) {
      const xs = a.points.map((p) => p[0]);
      const ys = a.points.map((p) => p[1]);
      return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
    }
    return null;
  }
  const show = (n) => rect(n.anchor) && act("view.set", { region: rect(n.anchor) });
  const review = (n, decision, text) => act("notes.review", text ? { id: n.id, decision, text } : { id: n.id, decision });
  const answer = (n, text) => {
    if (!text?.trim()) return;
    act("notes.post", { kind: "reply", reply_to: n.id, text: text.trim() });
    drafts[n.id] = "";
  };
  /// The note being answered, and the resolved ones that were opened.
  let replying = $state(null);
  let opened = $state({});
  async function reply(n, text, mentions) {
    const ok = await act("notes.post", { kind: "reply", reply_to: n.id, text, mentions });
    if (ok) replying = null;
    return ok;
  }
  const resolve = (n, resolved) => (delete opened[n.id], act("notes.resolve", { id: n.id, resolved }));

  // A link to a note: go to its place and bring it into view, once.
  let went = null;
  let list = $state(null);
  $effect(() => {
    const n = route.note && viewer.page?.slide && byId[route.note];
    const key = `${route.slide} ${route.note}`;
    if (!n || went === key) return;
    went = key;
    untrack(async () => {
      const root = byId[n.reply_to] ?? n;
      opened[root.id] = true;
      show(root);
      await tick();
      list?.querySelector(`[data-note="${CSS.escape(n.id)}"]`)?.scrollIntoView({ block: "center" });
    });
  });
  const picked = $derived(selectedIds().size);
  const post = (text, mentions) => act("notes.post", { text, mentions, anchor: picked ? "selection" : "view" });
  const control = (s, state) => act("notes.control", { session: s.id, state });
  const STATUS = { accepted: "Accepted", amended: "Amended", rejected: "Rejected", promoted: "Made an annotation" };
</script>

{#snippet words(n)}{#each pieces(n) as p, i (i)}{#if p.name}<b class="at">{p.name}</b>{:else}{p}{/if}{/each}{/snippet}

<div class="notes" bind:this={list}>
  {#if !viewOnly()}
    <!-- The page can be here before its slide is. -->
    <NoteBox label="Write a note" placeholder="Write a note" send="Add note" ready={!!viewer.page?.slide} onsend={post}
      about={`About ${picked > 1 ? `the ${picked} selected annotations` : picked ? "the selected annotation" : "the part of the slide in view"}`} />
  {/if}
  {#if !viewOnly()}
    <label class="check"><input type="checkbox" checked={viewer.page?.follow} onchange={(e) => act("notes.follow", { on: e.currentTarget.checked })} /> Let agents move my screen (Follow)</label>
  {/if}
  {#if !sessions.length}
    <p class="facts">No notes on this slide yet. What you write here, everyone who can open the project can read. When an agent reads the slide through Patina's MCP tools, what it says and finds shows here, with numbered pins on the slide.</p>
  {:else}
    <div class="line">
      <p class="facts grow">
        {data.proposed_findings ? `${data.proposed_findings} finding${data.proposed_findings === 1 ? "" : "s"} to check` : "Nothing to check"}{data.open_questions ? ` · ${data.open_questions} question${data.open_questions === 1 ? "" : "s"} for you` : ""}{news ? ` · ${news} new since ${clock(visit.before)}` : ""}
      </p>
    </div>
    {#each sessions as s (s.id)}
      <section class="session" aria-label={`Notes from ${s.agent}`}>
        <div class="who">
          {#if s.status === "live" && s.source !== "person"}<i class="live" title="Live"></i>{/if}
          <strong>{s.agent}</strong>
          {#if s.source !== "person"}<span class="badge">AI</span>{/if}
          {#if s.source !== "person"}<span class="muted">{s.title}</span>{/if}
          {#if s.status === "done"}<small class="muted">done</small>{/if}
          {#if s.status === "paused" || s.status === "stopped"}<span class="badge warn">{s.status}{s.held_by ? ` by ${s.held_by}` : ""}</span>{/if}
        </div>
        {#if s.goal}<p class="facts">Goal: {s.goal}</p>{/if}
        {#if s.source !== "person" && s.status !== "done" && !viewOnly()}
          <div class="line">
            {#if s.status === "live"}
              <button class="quiet" title="Hold the agent's next calls to this window until you resume it" onclick={() => control(s, "pause")}>Pause</button>
              <button class="quiet" title="Refuse the agent's calls to this window and its notes on this slide" onclick={() => control(s, "stop")}>Stop</button>
            {:else}
              <button class="quiet" onclick={() => control(s, "resume")}>Resume</button>
              {#if s.status === "paused"}<button class="quiet" onclick={() => control(s, "stop")}>Stop</button>{/if}
            {/if}
          </div>
        {/if}
        <ul>
          {#each s.notes as n (n.id)}
            {#if n.kind === "narration"}
              <li class="narration"><small>{clock(n.created)}</small> {n.text}{#if rect(n.anchor)} <button class="link" onclick={() => show(n)}>Show</button>{/if}</li>
            {:else if n.resolved && !opened[n.id]}
              <li class="note resolved" data-note={n.id}>
                <p class="cut">{n.text}</p>
                <div class="line"><small class="facts grow">Resolved by {n.resolved.by}</small><button class="quiet" aria-label="Show the resolved note" onclick={() => (opened[n.id] = true)}>Show</button></div>
              </li>
            {:else}
              <li data-note={n.id} class={["note", n.kind, n.status, { agent: !n.by_person && !n.review }]}>
                <div class="head">
                  {#if n.pin}<span class="pin">{n.pin}</span>{/if}
                  <strong>{n.by_person && n.kind === "observation" ? "Note" : (KIND[n.kind] ?? n.kind)}</strong>
                  {#if n.class}<span class="badge">{n.class}</span>{/if}
                  {#if n.confidence}<small class="muted">{n.confidence} confidence</small>{/if}
                  <small class="muted">{clock(n.created)}</small>
                  {#if fresh(n)}<span class="badge new">New</span>{/if}
                </div>
                {#if amending?.[0] === n.id}
                  <textarea aria-label="Your words" bind:value={amending[1]} rows="3"></textarea>
                  <div class="line">
                    <button class="solid" onclick={() => { if (amending[1].trim()) review(n, "amend", amending[1].trim()); amending = null; }}>Save</button>
                    <button class="quiet" onclick={() => (amending = null)}>Cancel</button>
                  </div>
                {:else}
                  <p>{@render words(n)}</p>
                {/if}
                {#if n.review?.original}<p class="facts">The agent wrote: {n.review.original.text}</p>{/if}
                {#if rect(n.anchor)}<button class="link" title="Fit this place in the view" onclick={() => show(n)}>Show {n.anchor_label ?? "where"}</button>{/if}
                {#if n.kind === "finding"}
                  {#if n.status === "proposed"}
                    {#if !viewOnly()}
                      <div class="line">
                        <button onclick={() => review(n, "accept")}>Accept</button>
                        <button onclick={() => review(n, "reject")}>Reject</button>
                        <button class="quiet" title="Accept it in your own words; the agent's stay on record" onclick={() => (amending = [n.id, n.text])}>Edit</button>
                        {#if n.anchor}<button class="quiet" title="Accept it and draw it as an annotation, with its class" onclick={() => review(n, "promote")}>Make annotation</button>{/if}
                      </div>
                    {:else}
                      <p class="facts">Proposed</p>
                    {/if}
                  {:else}
                    <p class="facts">{STATUS[n.status] ?? n.status}{n.review?.by ? ` by ${n.review.by}` : ""}{#if !viewOnly()} <button class="link" title="Take this decision back" aria-label={`Undo the decision on finding ${n.pin ?? ""}`.trim()} onclick={() => review(n, "clear")}>Undo</button>{/if}</p>
                  {/if}
                {/if}
                {#each n.replies ?? [] as r (r)}
                  {@const a = byId[r]}
                  {#if a}
                    <div class="reply" data-note={r}>
                      <div class="head">
                        <Face person={{ login: a.user && a.by_person ? a.user : a.author, display_name: a.author }} size={22} />
                        <strong>{a.author}</strong>
                        {#if !a.by_person}<span class="badge">AI</span>{/if}
                        <small class="muted">{clock(a.created)}</small>
                        {#if fresh(a)}<span class="badge new">New</span>{/if}
                      </div>
                      <p>{@render words(a)}</p>
                    </div>
                  {/if}
                {/each}
                {#if n.kind === "question" && !(n.replies ?? []).some((r) => byId[r]?.by_person) && !viewOnly()}
                  {#if n.options?.length}
                    <div class="chips" role="group" aria-label="Answers">{#each n.options as o (o)}<button onclick={() => answer(n, o)}>{o}</button>{/each}</div>
                  {/if}
                  <div class="line">
                    <input aria-label="Your answer" placeholder="Your answer" bind:value={drafts[n.id]} onkeydown={(e) => e.key === "Enter" && answer(n, drafts[n.id])} />
                    <button class="solid" onclick={() => answer(n, drafts[n.id])}>Send</button>
                  </div>
                {:else if replying === n.id}
                  <NoteBox label="Write a reply" placeholder="Reply" send="Reply" oncancel={() => (replying = null)} onsend={(text, mentions) => reply(n, text, mentions)} />
                {:else if !viewOnly()}
                  <div class="line">
                    {#if n.resolved}<small class="facts grow">Resolved by {n.resolved.by}</small>{/if}
                    <button class="quiet" onclick={() => (replying = n.id)}>Reply</button>
                    {#if n.resolved}<button class="quiet" onclick={() => resolve(n, false)}>Reopen</button>
                    {:else if n.kind !== "finding" || n.replies?.length}<button class="quiet" title="Close this note: it folds away, and nobody it mentions is waited for" onclick={() => resolve(n, true)}>Resolve</button>{/if}
                  </div>
                {/if}
              </li>
            {/if}
          {/each}
        </ul>
      </section>
    {/each}
  {/if}
</div>
