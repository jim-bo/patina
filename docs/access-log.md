# The access log

A Patina server keeps two logs. The **audit log** in `server.db` records
changes: sign-ins, edits, decisions, members, deletions. The **access log**
records reads: who opened, searched, downloaded or exported what. It is a
SQLite database of its own, `access.db` in the server's data folder, readable
by the server's account alone. `patina serve` keeps one too.

It is on unless `server.toml` turns it off. These are the settings and their
defaults:

```toml
[access_log]
enabled = true
required = false          # true: refuse to show anything that can't be logged
repeat_minutes = 30       # the same sign-in, reading the same thing again, adds no entry
# export_dir = "/var/log/patina"   # copy new entries here (below)
export_secs = 60
```

With `required = true`, a read whose entry cannot be written (a full disk,
say) gets a 503 and nothing is shown. Set it on a server that holds patient
data.

## What an entry holds

| Field | What |
| --- | --- |
| `id`, `at` | A running number, and the time in UTC |
| `actor` | The account's login |
| `session` | Tells one sign-in from another. It cannot be used to sign in |
| `address`, `client` | Where the request came from, and the program's own name for itself |
| `agent` | Whether an AI agent asked, through `/mcp` |
| `action` | What was read, below |
| `project`, `target` | The project's id, and the slide's, study's or figure's |
| `image` | The slide file's id, the same in every project that uses the file |
| `detail` | The label or macro image, the kind of export, the reader study, the [approved AI connection](ai-approval.md) |
| `hash` | Ties the entry to the one before it |

Entries hold ids, not names: a slide or case name can itself identify
someone, and so can the words of a DICOM search, so neither is written.

| Action | When |
| --- | --- |
| `slide.view` | A slide's image was read |
| `slide.label` | Its label, macro or other associated image |
| `slide.data` | Its annotations, detections, notes, display settings, PHI sheet or workflow answers |
| `slide.identifiers` | The real metadata values on the PHI sheet |
| `patients.data` | A project's tables of patients and samples. A search across projects makes an entry for each one it read |
| `project.browse` | A project's slide list, thumbnails, tags or review status |
| `figure.view` | A figure |
| `study.browse`, `study.case` | A reader study, or one of its cases |
| `dicom.search`, `dicom.view` | A search of a project's radiology studies; a study's files, metadata or images |
| `export` | A figure, a reader study's data, review decisions or a PHI certificate. Every one is written, however soon after the last |
| `viewer.agent` | An agent drove or photographed someone's open window |
| `agent.refused` | An AI agent asked for something it [may not see](ai-approval.md) |
| `home.browse`, `files.browse`, `log.read` | The home page, the server's file picker, either log |

A viewer reads a slide in hundreds of tiles. They make one entry each half
hour (`repeat_minutes`), not one each. Refused requests are not in the
log, except an agent's, and neither are public tiles read without signing in.

Slides opened in the desktop app from its own library do not go through a
server, so they are not in a server's log. They are in the desktop app's.

## The desktop app's own log

The desktop app keeps an access log too, `access.db` in its settings folder,
with the same fields and the same tamper check. It is written as things
happen, so it is all there after Patina quits or crashes.

| Action | When |
| --- | --- |
| `project.browse` | A project was opened |
| `slide.view` | A slide came on screen, however it was opened, also beside or over another |
| `dicom.view` | A radiology study came on screen |
| `slide.picture` | An agent was given a picture: the region, or the whole window |
| `export` | Something was written out, or copied to the clipboard. Every one |
| `command` | A person or an agent ran a command; `detail` names it. An agent's changes are written every time, its reads and a person's commands once each half hour |
| `agent.refused` | An AI agent asked for something it [may not see](ai-approval.md#the-desktop-app); `detail.command` names the command |

`actor` is the account on the computer, `address` the computer's name, and
`session` tells one run of the app from another. A command's arguments are
not written, since a note or a search can name a patient. A slide opened
outside a project has no id, so its **path** is written; a file name can
identify someone, so treat copies of the log with the same care as slides.

```sh
patina access-log --csv --since 2027-01-01
patina access-log verify
```

Settings go in `settings.json` in the settings folder, where a managed
computer can be given them. No command changes them, so an agent cannot turn
the log off:

```json
{ "access_log": { "enabled": true, "export_dir": "/var/log/patina", "export_secs": 60 } }
```

Give each computer an export folder of its own: every log counts from 1, so
`id` alone does not tell two computers' entries apart. If the log cannot be
written, Patina says so on screen and carries on.

## Reading it

- `GET /api/v1/access-log` lists entries, newest first: all of them for
  administrators, a project's for its owner. Filters: `project`, `actor`,
  `action`, `target`, `since`, `until`, `before`, `limit`.
- On the server, as JSON Lines or CSV, oldest first:

```sh
patina-server --data /srv/patina access-log --csv --since 2027-01-01 > january.csv
patina-server --data /srv/patina access-log --target <slide id>    # who saw this slide
```

## Tamper check

The database refuses to change or delete an entry, and each entry's hash
covers the one before it:

```sh
patina-server --data /srv/patina access-log verify
```

says whether every entry still follows from the last, and prints the newest
hash (`GET /api/v1/access-log/verify` does the same). Someone who can write
the file itself could rebuild the whole chain or cut off its end, so keep a
copy they cannot reach.

## Sending it to Snowflake, Splunk and others

With `export_dir`, the server copies new entries of **both** logs into that
folder every `export_secs` seconds, as `access-<first id>-<last id>.jsonl` and
`audit-<first id>-<last id>.jsonl`: one JSON object a line, with `log` saying which it
came from. Each file appears whole and is never added to. The first run
copies everything already in the logs. If the folder is not reachable, the
server logs an error and catches up later. After a crash a few lines may
come twice, so treat `log` and `id` together as the key.

Point whatever collects logs at the folder: a Splunk or Elastic agent, or a
sync to a bucket. Patina never deletes the files. For Snowflake, sync the
folder to a bucket it has a stage on, then:

```sql
CREATE TABLE patina_log (entry VARIANT);
CREATE PIPE patina_log_pipe AUTO_INGEST = TRUE AS
  COPY INTO patina_log FROM @patina_stage FILE_FORMAT = (TYPE = JSON);

SELECT entry:at::timestamp, entry:actor::string, entry:action::string
FROM patina_log
WHERE entry:log = 'access' AND entry:target = '<slide id>'
QUALIFY row_number() OVER (PARTITION BY entry:log, entry:id ORDER BY 1) = 1;
```

The Snowflake steps have not been run against a real account.

## Keeping it

Entries stay until the file is removed; Patina has no setting that deletes
them. How long to keep them is the institution's decision.
[backup.sh](https://github.com/jim-bo/patina/blob/main/deploy/backup.sh) copies `access.db` with the other databases.
