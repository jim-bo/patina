# One MCP server that also drives the open window

**Built.** Designed 2026-12-18.
How it works today: [Driving Patina from an AI agent](../../docs/mcp.md).
Work: [#108](https://github.com/jim-bo/patina/pull/108) to
[#111](https://github.com/jim-bo/patina/pull/111),
[#114](https://github.com/jim-bo/patina/pull/114),
[#118](https://github.com/jim-bo/patina/pull/118),
[#120](https://github.com/jim-bo/patina/pull/120).

## Why

An agent had to register two MCP servers, one for data and one for the app, and
lost the second whenever the window closed.

## Decided

- **An agent registers `patina-server` only.** Each open window keeps a
  connection to it, and the server passes view commands down that connection.
- **The desktop app starts the local server if none is running**, at a fixed
  address with a fixed token, so the registration survives a restart.
- **The server keeps running after the app quits.** Data tools then work with
  no window open. The server can also start the app when an agent needs it.
- **A few general tools pass commands on**, instead of a copy of every viewer
  command. Agents read the tool list once, and windows come and go.
- **Only the same signed-in person's windows can be driven.** A browser tab and
  a window on a remote server take part only once their owner turns it on, and
  a remote server gets no access to local files.
- **Desktop projects are reached through the window**, not the data tools.
  Keeping them on the local server would be a larger change, not agreed.
- **MCP goes over HTTP in general.** `--mcp-http` stays as the way without a
  server.
