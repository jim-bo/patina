/// Whether any in-memory note draft, reply, finding edit or question answer
/// holds non-whitespace text that would be lost if the page reloaded (#1138).
export function hasUnsentDrafts(entries) {
  for (const entry of entries) {
    if (!entry || typeof entry !== "object") continue;
    if (typeof entry.text === "string" && entry.text.trim().length > 0) return true;
    // An edit starts from the finding's own words: nothing is lost until they change.
    const [, text, before] = entry.amending ?? [];
    if (text?.trim() && text.trim() !== before?.trim()) return true;
    if (entry.answers && typeof entry.answers === "object") {
      for (const v of Object.values(entry.answers)) {
        if (typeof v === "string" && v.trim().length > 0) return true;
      }
    }
  }
  return false;
}
