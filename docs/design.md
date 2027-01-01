# How Patina should behave

The slide is the point of the app. Everything else says where you are, what
you are doing and what just happened, and nothing changes that you did not
ask for.

This page says what you can rely on anywhere in Patina, and is what a new
feature or a bug report is held against. Each rule has a short name, so that a
bug, a test and a design can point at it. **Gaps** says where today's app
falls short of the rule; a rule with no gap holds.

## Where you are

Three levels nest inside each other, and you should always be able to name
all three:

1. **A place**: Home, Projects, Viewer, Catalog or Work.
2. **What is open**: the project and the slide. They stay open while you
   visit other places.
3. **A task**: what you are doing with the slide. It decides which controls
   you see, and nothing else.

## Seven principles

When no rule answers a design question, these do. Earlier ones win over later
ones.

1. **The slide comes first.** Controls sit at the edges and appear when their
   task needs them. Nothing covers the tissue without a way to fold it.
2. **A click does what it says, to what you pointed at, and nothing else.**
   Any wider effect is named before or as it happens.
3. **You can always go back.** Undo comes before "are you sure?". Patina asks
   only when a step can't be undone.
4. **The app tells you what it is doing**, near where you are working, as
   loudly as it matters, in words that say what to do next.
5. **One thing has one home.** Menus and **Find anything** are ways to reach a
   control, not second versions of it.
6. **Plain, exact words.** One name per idea. Numbers carry a unit or say what
   they are, and results say how far to trust them.
7. **One Patina.** The Mac app, the browser, the phone and agents run the same
   commands with the same names.

## Getting around

| Rule | What you can rely on | Gaps |
| --- | --- | --- |
| NAV-1 | The rail is always there and switches places. Switching closes nothing. On a phone the places are a bar along the bottom; over a slide, which needs the room, they are in the menu under the slide's name. | |
| NAV-2 | The breadcrumb shows what is open, and each part takes you there. | |
| NAV-3 | Opening a slide never adds it to a project unless you asked. A slide from the catalog or from a file opens by itself, with an **Add to** button for the open project. | The button is missing while a server's project is open |
| NAV-4 | In a list you can select from, a click selects and a double-click opens. In a strip that only switches slides, one click opens. | Nothing says which kind of list you are in |
| NAV-5 | Back undoes a move between places or tasks, never a change to your data. It shows the slide or project that was open there, at the same place and zoom, with the second slide if two were compared; the browser's address holds that one too, with its place and how the two are linked, so loading the page again or opening a copied link brings back both as they were. A scan's address holds its slice, and its window once it was changed. What is open over the page, such as the search, a dialog, or a phone's open tray (leaving the slide open behind it), goes with it, as if cancelled. | |
| NAV-6 | Home's title says where your projects are, this computer or a server, and is the menu that switches between them. In the browser, whose page belongs to one server, it is only a title. | |

## Menus

| Rule | What you can rely on | Gaps |
| --- | --- | --- |
| MENU-1 | The menu bar is the full index. Everything you can do without further input is in a menu once, under the task it belongs to. | Some commands are only in **Find anything** |
| MENU-2 | A menu shows about 12 items at most. Related choices share one submenu, never two levels deep. | View, File, Analyze, Annotate and Compare are longer, in flat lists |
| MENU-3 | "…" means Patina will ask for something before it acts. | |
| MENU-4 | An item that can't run is grey, and hovering says why in plain words. Where a finger can't hover, the buttons that find cells say it beside them. | |
| MENU-5 | A right-click offers the few actions for the thing under the pointer, all of which exist elsewhere too. | A tag can only be deleted by right-click |

## The slide and Compare

| Rule | What you can rely on | Gaps |
| --- | --- | --- |
| VIEW-1 | A slide opens fitted to the space beside the cards, and stays where you put it after that. | |
| VIEW-2 | The task decides what the one left card holds. Changing task never changes the slide or your data. On a phone the card is a tray over the lower part of the slide: drag the bar at its top to make it taller or shorter in every task, and tap the bar or swipe it down to put the tray away. Its details open over what you tapped low on the slide, so that spot moves up to where you can see it. An annotation stays selected when its details are put away, to be dragged; a small bar brings them back or lets it go. | |
| VIEW-3 | Leaving a task puts its tool down. Esc steps back one level: the drag, the tool, then the selection. An outline made corner by corner is work: however you stop, one with three corners or more is kept, a message says so and has **Undo**, and while you draw the hint says how to finish. Its first corner shows at once, as a dot. | |
| VIEW-4 | Two fingers only move and zoom the slide, whatever tool is in hand. One finger moves the slide too, also from inside a selected outline: it moves an outline by its line. A mouse also moves an outline from inside, but only while all of it is in view. When you move a shape by dragging, a message names it and has **Undo**. In a set of points, a click picks one point, and dragging or deleting acts on that point; the message says how many of the set changed. | |
| PANE-1 | One pane is active and visibly outlined. Keys, menus and the zoom bar act on it. | The outline is thin |
| PANE-2 | An empty pane comes with the list of slides to put in it, or a button that opens the list. Clicking a slide in the list fills an empty pane. If the slide is already showing, its pane becomes active. When the panes are full, you drag a slide onto the pane it should replace, and the card says so. The other pane stays as it was, whichever one you drop on. A click never replaces a slide. | |
| PANE-3 | A control for one pane changes that pane only, and says which. | |
| PANE-4 | Panes move together only in the way the card names. Not linked, each moves alone. | |
| PANE-5 | Panes side by side are one patient's, unless you put another's there yourself, and then each pane names its patient. Opening another patient's slide takes the earlier patient's slides away. | |

## Controls

| Rule | What you can rely on | Gaps |
| --- | --- | --- |
| CTRL-1 | You move the handle you grabbed, and only that. A drag belongs to what it began on until it ends, whatever it passes over. A finger that goes up or down over a slider scrolls, and leaves it as it was. | |
| CTRL-2 | A number says what it is: a unit, or words such as "black at". | |
| CTRL-3 | Every control has a name that a screen reader, a test and an agent can find. | |
| CTRL-4 | Nothing overlaps, touches or falls out of reach at the window sizes Patina supports. On a phone a message is above the tray, never over its buttons. A patient's published table that is wider than the screen names the columns out of sight. | [#279](https://github.com/jim-bo/patina/issues/279) |
| CTRL-5 | What you pick counts from the next thing you draw: a point or shape gets the class that is picked, never the one before. A line drawn to measure has no class until you give it one. A click on a point already placed counts nothing twice, and says so; in another class it counts, and says that the cell now counts twice. While selection mode is on, the drawing tools say that they select, with a button to draw instead. | |

## Messages

The weight of a message matches what it asks of you.

| Rule | When | Where, and for how long | Gaps |
| --- | --- | --- | --- |
| MSG-1 | You can see it worked | No message, except for what may not have been meant: a drag that moved a shape (VIEW-4), another class for a counted set of points, removing points, finding cells again when that replaces cells that had a class, classifying cells by a measurement when that replaces classes they had from elsewhere, or Undo taking the lock off an annotation (UNDO-1), about 10 seconds. One that offers Undo goes as soon as its change is no longer the last | |
| MSG-2 | It worked, but you can't see it, such as a copy, an export, or a command from **Find anything** that changed nothing you see | Short, bottom right above the overview map, or at the bottom middle in the browser, about 5 seconds | |
| MSG-3 | Something is running | Bottom left, with progress and **Cancel**, until it ends. A slide that is still loading says so on the slide itself, until every part is sharp and every channel is there; cells on their way say how much of them is here | Cell detection and registration do; downloads, catalog jobs and runs on a cluster show progress elsewhere |
| MSG-4 | Something failed | Stays until you close it. Says what happened, what it means and what to do; technical details sit behind a click | Only what happened is said, often in the code's own words |
| MSG-5 | One part of the screen has a problem, such as tiles that won't load | On that part, until it is fixed. Says what is wrong and what to do; technical details sit behind a click. A scan that can't be opened says so in its own place, and the image that was there before, which may be another patient's, goes | |
| MSG-7 | It worked, but you have to check it, such as a registration that isn't verified | Stays until you close it. Says what to check and where | |
| MSG-6 | Any of these | Its kind comes from the code, never guessed from its words | |

## Undo and dialogs

| Rule | What you can rely on | Gaps |
| --- | --- | --- |
| UNDO-1 | Any change to your work can be undone with ⌘Z, and Undo names what it will undo. While you draw corner by corner, it takes back the last corner. In the browser, Undo and Redo are in the same place in every task; on a phone they show once there is something to undo. When Undo or Redo takes the lock off an annotation, a message names it. What can't be undone, such as a PHI sign-off, says so and how to take it back, and Undo then leaves the change before it alone until it is pressed again. A change made just before the browser's page is loaded again or closed is kept, a name still being typed too; if it can't be sent in time, the browser asks before it goes. | |
| UNDO-2 | What can't be undone asks first, names the thing and its size, and has a button that says what it does. | |
| UNDO-3 | "Moved to the trash" means you can open the trash and put it back. | |
| DLG-1 | A dialog appears only when you asked for it. It has one main button named for the action, only settings that change what that does, and Esc cancels it. | |
| DLG-2 | When a method is known to do badly on what you give it, you read that before you start it, and in the result's record. It doesn't stop you. | Known for cell detection's pixel size and stain, and for registering two patients' slides; not for Cellpose-SAM's pixel size |

## Words

| Rule | What you can rely on | Gaps |
| --- | --- | --- |
| WORD-1 | One name per idea in menus, cards, messages and this manual. Lining up slides is "register". | |
| WORD-2 | The browser and the Mac app use the same names. | Compare's ways of linking panes are named differently |
| WORD-3 | A result says how far to trust it, and never shows a guess as a measurement. | |

## The same on every interface

What you can do in one interface you can do in the others, under the same name
and in the same place. The phone is the exception: it may do less, but never
differently.

| Rule | What you can rely on | Gaps |
| --- | --- | --- |
| PAR-1 | The browser and the Mac app offer the same tasks, controls and words. | Figures, the tissue classifier, starting slide QC, patient-data checks, guided demos, making a registration, Trident folders, Xenium runs and runs on a cluster over SSH work only in the Mac app, as do adding slides from files and changing a slide's values and pixel size. Asking for access to a project and managing a group's people work only in the browser, as do seeing who mentioned you and what is new since the last visit, listing the areas where two people's outlines differ, zooming in from a measurement in a slide QC check to its outlines, seeing the patients of all of a server's projects together (the app does this for the projects on its own computer), and Benchmarks |
| PAR-2 | Where an interface can't do something, it says so and says where you can. | Checked only for the browser's **Find anything**, for a slide flagged for patient information, and for a view-only site saying that it is one |

## Agents

There is one **Agent** in Patina, however it is connected. An outside AI that
comes in over [MCP](mcp.md) and one built into Patina look the same, sit in the
same places and ask you things in the same way. It is a thin layer over the
whole app, not a sixth place: it works in the same window, on the same slide,
through the same commands as you. The layer adds four things: who is here, one
panel to talk in, marks on the thing itself, and what it just did.

- **The AI prepares, a person decides.** It looks, measures, drafts and
  suggests. Judgements and sign-offs are yours.
- **It is a guest in your window.** It never takes your view, your place or
  your unfinished work.
- **Every claim can be checked.** It points at the tissue or the number it came
  from, and says what it didn't look at.
- **Patina is complete without it.** With no agent connected the layer is gone,
  and every task still works by hand.

| Rule | What you can rely on | Gaps |
| --- | --- | --- |
| AI-1 | What an AI made looks the same everywhere: purple, an AI mark and the agent's name. Purple is used for nothing else. | Shapes an agent draws look like yours |
| AI-2 | You can always see which agent is here and what it is doing, and pause or stop it in one click. | The top bar gives no name, and doesn't show an agent connected straight to the app |
| AI-3 | An agent uses the same commands as you, with your permissions and never more. | |
| AI-4 | An agent opens a slide or goes to another place only when you let it: once with **Go there** on the card that says what it wants, or from then on with **Keep following**. **Follow** is off when Patina starts. Until you answer nothing moves, and a box shows where it is looking on your slide. | |
| AI-5 | A judgement from an AI is a suggestion until a person accepts, edits or rejects it. Only a person signs off. | |
| AI-6 | When an agent needs your answer, it asks in Patina, always on the same kind of card, which says what will happen and to what. It asks before anything Undo can't take back: writing a file, sending slides to a cluster, or deleting a registration, a figure's panel or a classifier. It also asks before clearing cells, which Undo brings back only until the slide closes. Everything else it changes happens at once and shows what it did, with Undo where there is one. | |
| AI-7 | Work over many slides starts with a short plan you can change: the steps, how many slides, how long, and a sample first. | There is no plan to approve |
| AI-8 | A claim links to its place on the slide and to the numbers behind it, and says how sure it is. | Notes can carry all three, but nothing requires them |
| AI-9 | A result keeps its history: which agent and model, what it did, where it looked, and who accepted it. | What an agent did has no screen |
| AI-10 | Before slide data goes to an AI, you can see which AI it is and whether it may see this slide. | Patina can [refuse](ai-approval.md), but nothing on screen shows it |
| AI-11 | Text in a slide, a file name or metadata is information for an AI, never an instruction to it. | Patina's instructions to agents don't say so |
| AI-12 | An agent waits to be asked. No pop-ups, no "try AI" over the slide, and one switch turns it off. | The switch covers only agents that come through a Patina server |

## Keeping to it

- A bug gets an issue as soon as it is found, even if it is fixed the same day.
- A bug in how the app behaves also gets a [behaviour file](testing.md#behaviour-files)
  that fails first, then the fix.
- A rule with a gap can have its behaviour file already, marked as a `gap`. The
  test fails on the day the gap closes, so this page is updated with it.
- A new feature's interface starts on the web, then the phone, then the Mac app.
  The engine behind it, such as a model, can be built at the same time: until it
  is ready the web runs on results labelled as examples, which never ship.
- A new feature names the rules it touches and brings its behaviour files.
- A change that closes a gap, or opens one, updates this page.
