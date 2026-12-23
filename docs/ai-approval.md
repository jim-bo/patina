# Which AI may see patient data

An AI agent connected to a Patina server acts for a person and can do only
what that person may. Whether the AI itself may receive patient data is a
different question, and one Patina cannot answer: it depends on the
institution's agreement with whoever runs the model. What Patina can do is
record the answer and hold every agent to it.

In `server.toml`:

```toml
[agents]
enabled = true             # false: no agent at all, /mcp is refused
phi = "approved"           # "any" (the default): an agent sees what its user may
checked_is_enough = false  # true: also slides on which only the automatic check found nothing
```

With `phi = "approved"`, only the AI connections an administrator has
approved see slides that may hold patient data. Any other agent gets:

- slides whose PHI status is `deidentified` or `public_source`, and
- a project's lists, reviews, figures and jobs, only while **every** slide in
  the project has one of those, because the lists name slides and cases.

A slide nobody has checked counts as holding patient data. Radiology studies
have no PHI status, so an unapproved agent never sees them, or a project's
findings, which describe them. Nor does it see
the server's file list, the logs, reader studies, or people's open windows.
It is told why, and the [access log](access-log.md) keeps each refusal as
`agent.refused`.

## Approving a connection

```sh
patina-server --data /srv/patina ai approve "Pathology assistant" \
  --service "Claude through our own cloud account" \
  --agreement "BAA 2026-114" --approved-by "Privacy office" --until 2027-12-31
patina-server --data /srv/patina ai token 1 jdoe --days 90
```

The first records who approved what, under which agreement, and until when.
The second prints a token, once, with which that AI acts for `jdoe`. Give it
to the AI program as its bearer token for `/mcp`:

```sh
claude mcp add --transport http patina-server https://patina.example.org/mcp \
  --header "Authorization: Bearer <the token>"
```

`ai list` shows every approval, ended ones too. `ai end 1` ends one, and its
tokens stop working at once. The same is at `/api/v1/ai-connections` for
administrators, and all of it is in the audit log.

**The token is how the server knows which AI is asking.** Programs name
themselves, and any program can claim any name. The access log's `detail.ai`
says which connection made each read. The token works at `/mcp`, and for
downloading files from the projects its user can see; it cannot sign in as
that person or approve another connection.

## The desktop app

The desktop app has a connection for agents of its own
([`patina --mcp`](mcp.md)), and it goes by two rules.

**The server's.** While a project from a server that asks for approval is
open, an agent connected to the app sees nothing of it but cleared slides.
An approved AI drives the window through that server's own MCP
(`viewer_call`), with the token the administrator issued.

**This computer's.** Slides on the computer follow `[agents]` in
`server/server.toml` in Patina's settings folder (on the Mac
`~/Library/Application Support/Patina/`), the same three settings as above.
`patina serve` reads them too. Restart both after changing it. Approvals work
the same way, with `patina ai`:

```sh
patina ai approve "Pathology assistant" --service "Claude through our own cloud account" \
  --agreement "BAA 2026-114" --approved-by "Privacy office"
patina ai token 1 --days 90
```

The token goes in `PATINA_AI_TOKEN` for `patina --mcp`, or is the bearer token
for `patina --mcp-http` and for `patina serve`'s `/mcp`:

```sh
claude mcp add patina-desktop -e PATINA_AI_TOKEN=<the token> -- /path/to/patina --mcp
```

An agent without one still works on public and de-identified slides. It is
refused:

- everything about a slide on screen that is not cleared, and radiology;
- a project's lists, while any slide in it is not cleared;
- pictures of the whole window, clicks and keys, figures, reader studies, My
  work and other projects, because any of them can name a patient.

A public slide opened straight from the catalog has not been checked, so add
it to a project first: there it is marked as public. The app asks a server
for its rule when it signs in. Each refusal is in the
[access log](access-log.md#the-desktop-apps-own-log).

Whoever can change files in the settings folder can change the setting and
approve an AI, and so can an agent allowed to run commands there. On a managed
computer, make `server.toml` read-only for the person.

## What this does not do

- It does not check that the agreement exists or covers what the AI does.
- It cannot tell whether a token went into the program it was issued for.
- An agent given a person's **own** sign-in and told to call the API instead
  of `/mcp` looks like that person. So does a person pasting a picture into a
  chat. Those need rules for people.
- A browser tab offers its tools to the page and to the browser's own agent
  ([WebMCP](web.md)). A server that asks for approval keeps WebMCP off, but a
  browser extension or a script typed into the page acts as the person.
