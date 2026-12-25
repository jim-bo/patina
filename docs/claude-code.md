# Claude Code and Patina

Claude Code can drive Patina through its MCP servers (see [MCP](mcp.md)) and
post [agent notes](notes.md) that you read live in the Notes panel. Three extras
make that work well:

- **The skill**, "Read a slide with Patina": tells Claude how to read a slide
  with Patina's tools: start a notes session, narrate briefly, anchor
  observations and findings to where it saw them, ask you with `notes_ask`,
  wait while you pause it, stop when you stop it, and end with a summary. It
  also tells Claude never to copy label text, file names or metadata
  identifiers into notes.
- **Two language guides**, one for pathology and one for radiology: the
  places where correct-sounding words say the wrong thing, such as "absent"
  for "not seen", or a percentage with no denominator. Claude loads the one
  that fits when it writes or checks notes, findings, legends or dataset
  descriptions. **No pathologist or radiologist has checked them yet**, and
  they say so themselves.
- **The mirror hook** (optional, off by default): after each Patina tool call
  and when a turn ends, what Claude wrote in the chat since the last time is
  posted as narration into its live notes session, so you can follow along in
  Patina without the terminal. It only posts while Claude has a live session
  in the one open window; it never starts one, and does nothing while the
  session is paused or stopped.

## Install

```sh
patina claude-code install            # the skills, into ~/.claude/skills
```

With `--claude-dir DIR` it goes into another Claude Code settings folder
(default `$CLAUDE_CONFIG_DIR`, else `~/.claude`). Claude Code picks the skills up
in new sessions. Run it again after updating Patina to get their new text.

To add the mirror hook as well, run it for an open profile:

```sh
PATINA_CONFIG_DIR=~/Patina-open patina claude-code install --mirror
```

This adds `PostToolUse` (for `mcp__patina-server__*` and
`mcp__patina-desktop__*` tools) and `Stop` hooks to `settings.json` in the
Claude Code settings folder. It keeps your other settings and hooks and saves
the old file as `settings.json.bak`. The hooks run `patina claude-code hook` in
the background, so they never slow Claude down, and they always exit 0.

**The mirror hook is refused for the usual settings folder**, the profile kept
for slides with PHI: chat text can repeat what Claude read, and it would land in
notes. The hook also does nothing there if someone adds it by hand. Use it with
a profile set by `PATINA_CONFIG_DIR` (see [MCP](mcp.md)).

## Remove

```sh
patina claude-code uninstall [--claude-dir DIR]
```

removes the skills and only Patina's hooks.

## How the hook finds the window

The hook reads the profile's local server address and MCP token (the ones the
desktop app writes for `patina-server`), calls `list_viewers`, and goes on only
when exactly one window is connected. It reads the newest live agent session
with `notes_list` and posts there with `notes_post` (kind `narration`, at most
about 4 KB a note). It remembers the last transcript line it mirrored per
Claude Code session under `<profile>/server/mirror/`, so nothing is posted
twice; on the first run it starts from your latest message, not the whole
conversation.
