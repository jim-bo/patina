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
  out_of_date_copy: { chip: "out of date, don't share", tone: "warn", says: "A newer copy was made, or the sign-off it was made from no longer stands" },
  flagged: { chip: "PHI?", tone: "warn", says: "The PHI check found something, and nobody has signed the slide off" },
  blackouts_unchecked: { chip: "check blackouts", tone: "warn", says: "The blackouts in this copy wait for a second person" },
  deidentified: { chip: "de-identified", tone: "quiet", says: "Signed off as de-identified" },
  nothing_found: { chip: "checked", tone: "quiet", says: "The PHI check found nothing, and nobody has signed the slide off" },
};
/// Whether someone has to look at the slide for patient information: this page
/// can say why, and the decision itself is made in the Mac app.
export const toDecide = (slide) => ["contains_phi", "flagged", "blackouts_unchecked"].includes(slide?.phi) || (!["original", "out_of_date_copy", "deidentified"].includes(slide?.phi) && !!slide?.tags?.some((t) => t.toLowerCase() === "needs-review"));
