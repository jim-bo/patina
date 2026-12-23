# Ink pass on slides it was not tuned on

Rules "2026-12-22" against those of 2026-12-15, at the overview the check uses.
The rules were tuned on the 60 pilot slides (`e2e/phi-pilot`), 34 TCGA slides
with real handwriting and 600 other TCGA slides, then frozen before the two
sets below were scored.

## Drawn-in writing

143 marks on 143 TCGA overviews with no ink, made by
`e2e/phi-pilot/heldout.py`: eight handwriting fonts the pilot did not use, new
identifiers, sizes and places. (200 were planned; 57 found no room.) It shares
the pilot's drawing code, so it is not a fully independent test.

| Writing | Slides | Possible writing, before | after | Nothing at all, before | after |
|---|---|---|---|---|---|
| on glass | 7 | 2 | 7 | 3 | 0 |
| dark, over tissue | 22 | 18 | 21 | 0 | 0 |
| red, blue or green, over tissue | 32 | 8 | 27 | 5 | 1 |
| label edge in the scan | 30 | 26 | 30 | 0 | 0 |
| small (1-1.6 mm) | 24 | 11 | 22 | 8 | 2 |
| worn grey | 3 | 0 | 3 | 3 | 0 |
| cut off by the edge | 25 | 9 | 19 | 4 | 0 |
| **all** | **143** | **74** | **129** | **23** | **3** |

The rest were called pen marks.

## Public slides as they are

900 TCGA diagnostic slides, one per patient, none seen before
(`ink-held-out.txt`):

| | before | after |
|---|---|---|
| called possible writing | 8 | 29 |
| of those, with marker on the slide | 8 | 26 |
| pen mark only | 186 | 168 |

One Claude session looked at the overviews of all 197 slides with a mark. Six
have writing or cut-off letters; the old rules called one of them writing, the
new ones all six. One more (TCGA-FJ-A3Z9) has a loop that could be a 6 and is
called a pen mark. The three without marker are pale tissue, a fold and margin
dye. The 703 slides with nothing found were not looked at.
