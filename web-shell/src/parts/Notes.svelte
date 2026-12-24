<script>
  // Notes on this slide. A person writes theirs here, about the selected
  // annotations or the part in view. Below, everyone's: also what an agent
  // reading it through Patina's MCP tools said and found, live. Findings are
  // the person's to accept, reject, put in their own words or make into an
  // annotation; questions wait for their answer; a running agent can be
  // paused or stopped. The same commands as the app's Notes panel.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, keys, selectedIds } from "../lib/shell.svelte.js";
  import { viewOnly } from "../lib/session.svelte.js";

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
  const clock = (t) => (t ? new Date(t).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }) : "");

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
  let mine = $state("");
  const picked = $derived(selectedIds().size);
  let posting = $state(false);
  // The page can be here before its slide is.
  const ready = $derived(!!mine.trim() && !posting && !!viewer.page?.slide);
  async function post() {
    const text = mine.trim();
    if (!ready) return;
    posting = true;
    if (await act("notes.post", { text, anchor: picked ? "selection" : "view" })) mine = "";
    posting = false;
  }
  const control = (s, state) => act("notes.control", { session: s.id, state });
  const STATUS = { accepted: "Accepted", amended: "Amended", rejected: "Rejected", promoted: "Made an annotation" };
</script>

<div class="notes">
  {#if !viewOnly()}
    <form onsubmit={(e) => { e.preventDefault(); post(); }}>
      <textarea aria-label="Write a note" placeholder="Write a note" rows="2" bind:value={mine}></textarea>
      <div class="line">
        <small class="facts grow">About {picked > 1 ? `the ${picked} selected annotations` : picked ? "the selected annotation" : "the part of the slide in view"}</small>
        <button class="solid" aria-disabled={!ready}>Add note</button>
      </div>
    </form>
  {/if}
  {#if !viewOnly()}
    <label class="check"><input type="checkbox" checked={viewer.page?.follow} onchange={(e) => act("notes.follow", { on: e.currentTarget.checked })} /> Let agents move my screen (Follow)</label>
  {/if}
  {#if !sessions.length}
    <p class="facts">No notes on this slide yet. When an agent reads the slide through Patina's MCP tools, what it says and finds shows here, with numbered pins on the slide.</p>
  {:else}
    <div class="line">
      <p class="facts grow">
        {data.proposed_findings ? `${data.proposed_findings} finding${data.proposed_findings === 1 ? "" : "s"} to check` : "Nothing to check"}{data.open_questions ? ` · ${data.open_questions} question${data.open_questions === 1 ? "" : "s"} for you` : ""}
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
            {:else}
              <li class={["note", n.kind, n.status, { agent: !n.by_person && !n.review }]}>
                <div class="head">
                  {#if n.pin}<span class="pin">{n.pin}</span>{/if}
                  <strong>{n.by_person && n.kind === "observation" ? "Note" : (KIND[n.kind] ?? n.kind)}</strong>
                  {#if n.class}<span class="badge">{n.class}</span>{/if}
                  {#if n.confidence}<small class="muted">{n.confidence} confidence</small>{/if}
                  <small class="muted">{clock(n.created)}</small>
                </div>
                {#if amending?.[0] === n.id}
                  <textarea aria-label="Your words" bind:value={amending[1]} rows="3"></textarea>
                  <div class="line">
                    <button class="solid" onclick={() => { if (amending[1].trim()) review(n, "amend", amending[1].trim()); amending = null; }}>Save</button>
                    <button class="quiet" onclick={() => (amending = null)}>Cancel</button>
                  </div>
                {:else}
                  <p>{n.text}</p>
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
                  {#if byId[r]}<p class="reply"><b>{byId[r].author}:</b> {byId[r].text}</p>{/if}
                {/each}
                {#if n.kind === "question" && !(n.replies ?? []).some((r) => byId[r]?.by_person) && !viewOnly()}
                  {#if n.options?.length}
                    <div class="chips" role="group" aria-label="Answers">{#each n.options as o (o)}<button onclick={() => answer(n, o)}>{o}</button>{/each}</div>
                  {/if}
                  <div class="line">
                    <input aria-label="Your answer" placeholder="Your answer" bind:value={drafts[n.id]} onkeydown={(e) => e.key === "Enter" && answer(n, drafts[n.id])} />
                    <button class="solid" onclick={() => answer(n, drafts[n.id])}>Send</button>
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
