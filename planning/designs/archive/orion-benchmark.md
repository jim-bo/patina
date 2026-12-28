# Archived: ORION in Patina, Viv and Minerva

**Measured on 2026-12-19; out of date.** The viewer has changed a great deal
since, so don't quote these as today's numbers.

One multiplex slide (ORION CRC33, 19 channels, 443,514 cells) was opened in three
web viewers over a 50 Mbit/s connection, with the same steps, in a browser
without a graphics card.

| | Patina | Viv | Minerva |
| --- | --- | --- | --- |
| Open the whole slide | 35.5 s, 123 MB | 3.7 s, 4.7 MB | 1.1 s, 5.2 MB |
| Six zoom steps | 8.5 s, 15 MB | 20 s, 82 MB | 3 s, 12 MB |
| Change a channel's contrast | At once | At once | Not possible |

## What it showed

- Small ready-made tiles pay off when zooming: Patina moved a fifth of Viv's
  data.
- Opening was Patina's weak point. It fetched raw overview tiles twice and the
  whole cell table before the first view.
- Minerva is fastest because its channel groups and contrast are fixed when a
  story is made.

Patina's opened slide included the cell outlines, which the other two do not show.
