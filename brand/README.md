# Patina brand kit

The full guide with pictures: https://claude.ai/artifact/Q96rRFtssRVsYQDUv6Pg9k

Patina is an open-source viewer for cancer imaging: pathology slides and radiology scans, in one place. This guide explains its logo and how to use it.

## What the logo means

The logo is a capital P that is part metal and part tissue.

A patina is the green layer that forms on copper as it ages. The stem of the P is bare copper. The bowl is a ring of tightly packed cells, like tissue under a microscope, and they have turned green. One cell at the bottom is still light copper, just starting to change.

So the P says three things: the name, the subject (tissue and cells), and the idea that looking closely over time adds something of value.

**In one sentence:** a copper P whose bowl is made of tissue cells turning green.

**Alt text for images:** "Patina logo: a copper letter P with a bowl of green cells".

## Which file to use

| Where | File |
| --- | --- |
| Web page or slide, light | `patina-beside-color-on-light.svg` |
| Web page or slide, dark | `patina-beside-color-on-dark.svg` |
| Square or narrow space | `patina-below-…` |
| Printing the web address | `patina-bio-beside-…` |
| The name is already nearby | `patina-logo-…` |
| Smaller than 48 px | `patina-small-…` |
| The header of a web page | `patina-small-beside-…` |
| One ink, or on a photo | the `black` or `white` files |
| Browser tab | `favicon.svg` and `favicon.ico` |

Use SVG wherever you can. The PNG files have clear backgrounds and are for places that do not take SVG.

## Color

Copper and green carry the logo. Each has a version for light backgrounds and a slightly brighter one for dark backgrounds.

| Color | On light | On dark |
| --- | --- | --- |
| `copper` | #B8703A | #C98248 |
| `copper-light` | #E0A766 | #EDBB80 |
| `green-pale` | #8CC9B9 | #A3DACB |
| `green-mid` | #64A694 | #6FB8A4 |
| `green-deep` | #2F7D6D | #3C9683 |
| `ink` | #14191C | #E9ECEF |
| `ground` | #FFFFFF | #0E1113 |

On white, only `green-deep` (4.9:1) and `ink` (17.7:1) are readable as body text. The lighter greens and light copper are for shapes.

## The name

In the logo, the name is lowercase: **patina**. In a sentence, write **Patina** with a capital. The web address is always **patina.bio**.

The lettering is Outfit SemiBold, saved as shapes, so no font is needed to show the logo. Outfit is free to use under the SIL Open Font License. The front page headings can use it too. Body text stays in Inter.

## Space and size

- Leave one stem width empty on every side.
- Use the full logo from 48 pixels tall, and the small logo from 16 to 47 pixels.
- Do not stretch, tilt, recolor or add effects.


## What is in this folder

- `logo/`, `logo-small/`, `logo-with-name/`: SVG and PNG, each in color for light, color for dark, black and white.
- `icons/`: favicon, web and phone icons, Mac icon (`.icns`), `site.webmanifest`, and `head-snippet.html` with the lines a web page needs.
- `colors/patina-colors.css`: the colors as CSS variables.
- `font/`: Outfit and its license.
