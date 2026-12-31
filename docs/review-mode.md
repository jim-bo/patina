# Review mode

Review mode is how a reviewer works through the cases a workflow hands
them, from the first to the last, without leaving the slide. It answers
three things the 2026-12-16 TCGA run showed were missing: where am I in the
whole obligation, how do I get to another case without closing anything,
and what happens after I sign off.

![Review mode: the case bar above the slide, the decision sheet beside it](screenshots/review-mode.png)

## Entering and leaving

**Continue** (or **Check**, for a second check) on a My work row enters
review mode at that case. So does `work.enter`, with:

| Argument | Meaning |
| --- | --- |
| `server` | The server's URL or name; leave out (or `local`) for this computer's library |
| `workflow` | One workflow's cases; leave out for every case of yours on that store |
| `project`, `case`, `role`, `slide` | What to open first; leave out for the first case that needs you |

A row on a server's My work enters that row's workflow, and so does a row
of a library run other than PHI review (Slide QC, say): its slides open
with the run's check beside them instead of the decision sheet, and saving
the check moves on. The library has no
workflows of its own for PHI review (each project has an implicit one), so
the library's mode takes every case of yours in every library project, and
moving on crosses projects.

**Back to My work** in the bar (or `work.leave`) closes the case and shows
My work, read again from the library and every signed-in server. File >
Close project leaves the mode too, and also reads My work again, for the
server as well as the library.

## The case bar

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ PHI review  Case 3 of 10  TCGA-3X-AAVA        Case view  Approve case  ‹ Previous  Next case ›  Summary  Back to My work │
│ ■ ■ [□] □ □ □ □ □ ▨ □     4 to review · 1 second look · 5 signed off   [███████░░░ 5 of 10 cases done] │
│ Slides: DX1  TSA      Signed off TCGA-3X-AAV9 DX1 · opened TCGA-3X-AAVA TSA  [Stay on DX1]  │
├────────────────────────────────────────────────────────────┬─────────────────────────┤
│                                                            │ Guidance: PHI review    │
│                      the slide                             │ PHI review              │
│                                                            │ (decision sheet)        │
│                                                            │ … Sign off              │
└────────────────────────────────────────────────────────────┴─────────────────────────┘
```

The bar is a panel across the top of the window, above the slide and
everything floating over it, so it never covers either:

- **Row 1**: the workflow's name, *case N of M*, the open case (and its
  project when the mode spans projects), [**Case view**](#the-case-view),
  [**Approve case**](#approve-case), **‹ Previous** / **Next case ›**,
  **Summary** and **Back to My work**.
- **Row 2**: one mark per case in a fixed order (by project, then case;
  second checks last), filled green when done, outlined in its stage's
  colour otherwise (blue to review, amber for a second look or sent back,
  grey waiting for the check or a second check), the open case outlined.
  Hover for the case's stage; click to open it. Then slides per stage and
  a progress bar of cases done, and the **Move on after sign-off** setting.
  **Riskiest first** (shown when cases differ in risk; `work.risk-first`)
  orders the cases by what the PHI check and an agent's triage saw
  together ([phi.md](phi.md#triage-and-the-certificate)) instead; the
  choice is kept between sessions.
- **Row 3**: **AI: n findings to review** when an agent left findings or
  questions on the open slide ([notes.md](notes.md#reviewing-a-projects-notes)):
  its menu has **Show**, **Accept** and **Reject** for each; then what an
  agent's triage said of the open case, when there is
  one ([review.md](review.md#an-agents-triage)); the open case's slides when it has more than one (click to
  open; hidden while the case view shows them), and what moving on just did, with **Stay on …** to go back.

The order is fixed when the mode starts so marks do not jump about as
stages change; cases handed out later go at the end, and a case the store
stops listing (a second check confirmed, a case taken back) stays as done.

A case is done when every slide is signed off (or waits only for someone
else's second check). A slide sent for a second look keeps its case open.

A slide of a PHI review case that has not been checked yet shows the PHI
review panel too, with **Check for PHI** in place of the questions. The
button checks the open slide only, whatever is selected in the project.

## The case view

**Case view** (Alt+G; `work.case-view {show}`) puts every slide of the open
case on one screen in place of the slide, as large as fits, with the case's
name and whether it is ready to approve above them. Each tile shows:

- the slide's overview: its stored thumbnail at once, then a sharper picture
  as each is read (four at a time), fluorescence in Auto contrast;
- the boxes on it: `Candidate` (the PHI check's, a detector's or an agent's)
  in amber, `Redact` in red;
- the agent's tier, with its reason on hover;
- the channels its picture leaves out. A fluorescence slide opens with its
  autofluorescence and blank channels off, and with at most six others on, so
  writing in one of the rest can't be seen. **Show every channel** above the
  tiles (`all_channels`) draws them all, and stays on from case to case;
- signed off, ready (and how many suggestions stand), or why it is in the
  way of approving the case.

Click a tile to open that slide at full resolution with its decision sheet;
Alt+G comes back. Next, previous and approve keep the view and show the next
case in it.

## Approve case

**Approve case** (Alt+Enter; `work.approve-case`) signs off every slide of
your open PHI review case that is not signed off yet, then opens the next
case. Suggested answers still standing on unanswered items are taken as your
answers; answers you gave yourself stay.

It is all or nothing. Nothing is signed off, and each slide in the way is
named with its reason, if any slide:

- has an item with no answer and no suggestion, or one that is *unsure*;
- has anything to remove (an answer or suggestion of redact, strip, drop or
  crop): approving certifies the images as they stand, so that slide needs
  its own sign-off and a de-identified copy;
- waits for a second look, or was sent back by its second checker;
- has not been checked (given first, whatever else is in the way: open the
  slide and choose **Check for PHI** on its sheet), was checked under older
  rules, or its file changed since;
- joined the case after it was shown to you;
- was put in a risky tier by an agent (`look` or `text`):
  open it and sign it off on its own, then approve the rest.

Channels that were not shown don't stop an approval; the view only says so.

Every slide not signed off yet must also have been on your screen in this
review: opened, or shown whole in the case view with its picture loaded. If
one has not, Approve case opens the case view instead. The app checks this;
the server cannot. Only a person approves; agents are
refused. On a server it is `POST .../review/approve-case`, and each slide is
audited as `review_sign_off` with `case_approval: true` and how many
suggestions were accepted. The slide keeps the pair `review.case_approval`.

## Moving on

After **Sign off**, **Send for a second look**, or a second check's
**Confirm** or **Send back**, the mode reads the cases again from their
store and opens the next slide that needs you: the open case's later
slides, then its earlier ones, then the following cases in bar order,
wrapping round. A slide needs you when it is to review or sent back to you,
or, in a case you second-check, waiting for your second check. Slides sent
for a second look come last: once nothing else is left they come up in
the same order, so a reviewer working alone gets back to them, and the
slide just sent is never the one opened next. The bar says what
happened ("Signed off TCGA-3X-AAV9 DX1 · opened TCGA-3X-AAVA TSA") with a
**Stay on …** button (`work.stay`) that goes back.

**Move on after sign-off** is on unless turned off; the choice is kept
between sessions (`work.auto-advance {on}`). Off, the slide stays open and
the bar says what was done. `review.sign-off`, `review.second-look` and
`review.second-check` also take `advance: false` to stay once.

When nothing is left for you (second looks included) the summary opens
after the last sign-off: cases, slides signed off,
of those how many contain PHI (and need a de-identified copy) and how many
are de-identified as they stand, second looks, slides sent back and second
checks, with **Back to My work**. **Summary** in the bar (`work.summary`)
shows it at any time.

## Both stores, and roles

The mode reads My work through the same code the start screen uses
(`patina_core::work`), from the library or from the server's `my-work`
route, so a library case and a server case behave alike. On a server the
stages come from the server after every sign-off, so another reviewer's or
an agent's changes show up then (or with `work.position {refresh: true}`).

A second checker's mode holds the cases waiting for their second check
(My work's `second_check` rows), not the first reviewer's queue; a slide
needs them only while it waits for that check. The server never hands a
second check to the person who signed the slide off, and the sheet shows
no second-check buttons to the signer.

The mode adds no way to sign off or second-check: those stay
`review.sign-off`, `review.withdraw` and `review.second-check`, which only a person may run
(`person_only`). Agents may enter the mode, move between cases and read the
position, as they may read the sheet.

## The review queue and review mode

The older review queue (`review.start`, [review.md](review.md#review-queues))
works through one project's slides that carry a tag, recording one of four
slide-level decisions (pen mark, text, clear, unsure), with ←/→/N to move.
It predates workflows: it knows nothing of cases, assignments, stages or
other projects, and its order is a pair written into the project.

Review mode is not built on it, and does not replace it:

- They answer different questions. The queue is a triage pass over a tag
  (a de-identification pipeline's flags), often blind; the mode is a
  person's share of a workflow, case by case, across projects, with the
  decision sheet.
- Folding the mode into the queue would mean tagging slides to queue them
  and writing an order into each project, and still not reach cases in
  other projects or on a server's My work.
- The queue has users and documented scripts (`review.export`,
  `review.import-candidates`), so it stays as it is.

They do not run together: entering review mode stops a running queue, and
starting a queue leaves review mode, since both would move on after a
decision.

## Commands

| Command | Shortcut | What it does |
| --- | --- | --- |
| `work.enter` | | Enter review mode (see above); returns the position |
| `work.position` | | The workflow, the open case (index of total, its slides), every case with its stage, counts, cases done, `finished`, `auto_advance`, what moving on did; `refresh: true` reads the cases again; `active: false` outside the mode |
| `work.next-case` | Alt+↓ | The next case in the bar, at its first slide that needs you |
| `work.previous-case` | Alt+↑ | The previous case |
| `work.next-slide` | Alt+Page Down | The open case's next slide |
| `work.previous-slide` | Alt+Page Up | The open case's previous slide |
| `work.open-case` | | `case` (with `project`, `role`, `slide` as needed): open it in place, as clicking its mark does |
| `work.stay` | | Go back to the slide moving on left |
| `work.auto-advance` | | `on`: move on after sign-off, or not |
| `work.summary` | | The summary; `show` opens or closes its window |
| `work.leave` | | Leave the mode and show My work, read again |

The navigation commands are greyed out (and refused) outside the mode.
