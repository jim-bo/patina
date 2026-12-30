// Where a slide stands with patient information (PHI), as the chip in a slide
// list says it. The server works it out (PhiStanding in patina-core; phi.test.mjs
// compares these words with the Mac app's). A slide that nobody checked,
// and one from a public dataset, have no chip.
/// A tag as people read it. The PHI check puts `needs-review` on a slide, and
/// the review it queues for is of patient information, not of the scan's
/// quality (tag_words in patina-core's review.rs has the same words).
export const tagWords = (tag) => (tag.toLowerCase() === "needs-review" ? `${tag} (patient information)` : tag);
export const PHI = {
  contains_phi: { chip: "PHI", tone: "bad", says: "Someone found patient information in it" },
  original: { chip: "original", tone: "warn", says: "A de-identified copy was made from it: share the copy" },
  flagged: { chip: "PHI?", tone: "warn", says: "The PHI check found something, and nobody has signed the slide off" },
  blackouts_unchecked: { chip: "check blackouts", tone: "warn", says: "The blackouts in this copy wait for a second person" },
  deidentified: { chip: "de-identified", tone: "quiet", says: "Signed off as de-identified" },
  nothing_found: { chip: "checked", tone: "quiet", says: "The PHI check found nothing, and nobody has signed the slide off" },
};

const SECTION_LABEL = {
  metadata: (n) => (n === 1 ? "1 metadata field" : `${n} metadata fields`),
  label: (n) => (n === 1 ? "label image" : `${n} label findings`),
  macro: (n) => (n === 1 ? "macro image" : `${n} macro findings`),
  marks: (n) => (n === 1 ? "1 mark on the slide" : `${n} marks on the slide`),
};

/// Summarize a slide's PHI decision sheet by kind/count only — never its
/// values or excerpts — so the browser can explain why a slide is flagged.
export function summarizeSheet(sheet) {
  const items = Array.isArray(sheet?.items) ? sheet.items : [];
  if (!items.length) return "";
  const counts = {};
  for (const item of items) {
    const key = item?.section;
    if (key && SECTION_LABEL[key]) counts[key] = (counts[key] ?? 0) + 1;
  }
  const parts = Object.keys(SECTION_LABEL)
    .filter((k) => counts[k])
    .map((k) => SECTION_LABEL[k](counts[k]));
  return parts.length ? parts.join(", ") : `${items.length} ${items.length === 1 ? "finding" : "findings"}`;
}

export const PHI_DECIDE_WHERE =
  "The PHI decision sheet is in the Patina desktop app (Review > PHI decision sheet). Open this slide there to inspect findings and sign it off.";

