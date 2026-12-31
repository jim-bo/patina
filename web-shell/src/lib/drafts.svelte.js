// What someone is still writing about a slide: kept while the page is open, so
// going Back, changing task or turning the phone loses none of it. Only in
// memory: a note can be about a patient, and signing out loads the page anew.
import { route } from "./router.svelte.js";
import { hasUnsentDrafts } from "./drafts.js";

const kept = new Map();
function keep(key, empty) {
  if (!kept.has(key)) {
    const d = $state(empty);
    kept.set(key, d);
  }
  return kept.get(key);
}

const here = () => `${route.project}/${route.slide}`;

/// The words of one text box on the open slide, and for a new note the place
/// it is about: { text, about }.
export const draft = (what) => keep(`${here()}/${what}`, { text: "", about: null });
/// What else is half done in the open slide's notes: the note being replied
/// to, the finding being put in one's own words as [id, text, the text it had],
/// and the answers to questions by note.
export const unfinished = () => keep(here(), { replying: null, amending: null, answers: {} });
/// Drop all in-memory drafts (for example when signing out).
export const clearDrafts = () => kept.clear();

if (typeof addEventListener === "function") {
  addEventListener("beforeunload", (e) => {
    if (hasUnsentDrafts(kept.values())) {
      e.preventDefault();
      e.returnValue = "";
    }
  });
}
