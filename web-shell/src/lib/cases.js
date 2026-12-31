// Helpers for reading, suggesting and changing a slide's `Case` metadata.
// Matches `Slide::value` in patina-core: a person's value ("user") wins over
// imported/catalog values, which win over the slide file's ("reader").

export const CASE_KEY = "Case";

const sourceRank = (source) => (source === "user" ? 0 : source === "reader" ? 2 : 1);

/// The winning value for `key` (case-insensitive) on a slide, matching
/// `patina_core::project::Slide::value`.
export function pairValue(slide, key) {
  const want = key.toLowerCase();
  let best = null;
  let bestRank = 3;
  for (const kv of slide?.metadata ?? []) {
    if (kv.key.toLowerCase() !== want) continue;
    const r = sourceRank(kv.source);
    if (r < bestRank) {
      best = kv.value?.trim() || null;
      bestRank = r;
    }
  }
  return best;
}

/// Summary of the current case across `slides`:
/// - `same`: the shared case when every slide has the exact same non-empty case, else null
/// - `mixed`: true when the slides do not all share one case (or some have one and some don't)
/// - `any`: true when at least one slide has a non-empty case
export function caseState(slides) {
  if (!slides.length) return { same: null, mixed: false, any: false };
  const vals = slides.map((s) => s.case ?? pairValue(s, "case"));
  const nonEmpty = vals.filter(Boolean);
  const distinct = new Set(nonEmpty);
  const allSame = nonEmpty.length === slides.length && distinct.size === 1;
  return {
    same: allSame ? nonEmpty[0] : null,
    mixed: nonEmpty.length > 0 && !allSame,
    any: nonEmpty.length > 0,
  };
}

/// Distinct existing case names in the project, sorted naturally, to suggest
/// while typing so one patient does not get two spellings.
export function knownCases(slides = [], patients = []) {
  const byLower = new Map();
  const add = (raw) => {
    const v = raw?.trim();
    if (!v) return;
    const k = v.toLowerCase();
    if (!byLower.has(k)) byLower.set(k, v);
  };
  for (const s of slides) add(s.case ?? pairValue(s, "case"));
  for (const p of patients) if (p?.name && !p.key?.startsWith("scan ")) add(p.name);
  return [...byLower.values()].sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
}

/// A scan's title where it is shown by itself: the patient, what kind of scan
/// it is, and its own name (`called`), each unless the name says it already.
/// Two patients' studies can have the same name.
export function scanTitle({ name, label }, patient, called = name) {
  if (name === label) return [patient === label ? null : patient, called].filter(Boolean).join(" ");
  const words = (t) => t.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean).join(" ");
  const says = (part) => !part || ` ${words(name)} `.includes(` ${words(part)} `);
  const first = [patient, label].filter((part) => !says(part)).join(" ");
  return first ? `${first} · ${called}` : called;
}

const caseEntries = (slide) => (slide.metadata ?? []).filter((kv) => kv.key.toLowerCase() === "case");

/// Group `(slideId, source, key, value)` entries into minimal `metadata/set`
/// calls (one per unique `(source, key, value)`).
function groupSets(entries) {
  const map = new Map();
  for (const { slide, source, key, value } of entries) {
    const k = JSON.stringify([source, key, value]);
    if (!map.has(k)) map.set(k, { path: "/metadata/set", body: { slides: [], source, pairs: [[key, value]] } });
    map.get(k).body.slides.push(slide);
  }
  return [...map.values()];
}

/// Plan the exact forward and undo REST requests (`{ path, body }`) to set
/// `slides` to `value`, or remove their case when `value` is blank.
export function planCaseChange(slides, value) {
  const to = (value ?? "").trim();
  if (to) {
    const changed = slides.filter((s) => (s.case ?? pairValue(s, "case")) !== to);
    if (!changed.length) return { forward: [], undo: [] };
    const forward = [];
    const undo = [];
    const staleUserKeys = new Map();
    const hadNoUser = [];
    const prevUserEntries = [];
    const dropCanonicalOnUndo = [];

    for (const s of changed) {
      const userEntries = caseEntries(s).filter((kv) => kv.source === "user");
      if (!userEntries.length) {
        hadNoUser.push(s.id);
      } else {
        for (const kv of userEntries) {
          prevUserEntries.push({ slide: s.id, source: "user", key: kv.key, value: kv.value });
          if (kv.key !== CASE_KEY) {
            if (!staleUserKeys.has(kv.key)) staleUserKeys.set(kv.key, []);
            staleUserKeys.get(kv.key).push(s.id);
          }
        }
        if (!userEntries.some((kv) => kv.key === CASE_KEY)) dropCanonicalOnUndo.push(s.id);
      }
    }

    forward.push({
      path: "/metadata/set",
      body: { slides: changed.map((s) => s.id), source: "user", pairs: [[CASE_KEY, to]] },
    });
    for (const [key, ids] of staleUserKeys) {
      forward.push({ path: "/metadata/remove", body: { slides: ids, source: "user", keys: [key] } });
    }

    undo.push(...groupSets(prevUserEntries));
    const removeCanonical = [...hadNoUser, ...dropCanonicalOnUndo];
    if (removeCanonical.length) {
      undo.push({ path: "/metadata/remove", body: { slides: removeCanonical, source: "user", keys: [CASE_KEY] } });
    }
    return { forward, undo };
  }

  // Removing case from every source on slides that have any `case` entry.
  const withCase = slides.filter((s) => caseEntries(s).length > 0);
  if (!withCase.length) return { forward: [], undo: [] };
  const keys = [...new Set(withCase.flatMap((s) => caseEntries(s).map((kv) => kv.key)))];
  const forward = [{ path: "/metadata/remove", body: { slides: withCase.map((s) => s.id), keys } }];
  const removed = withCase.flatMap((s) => caseEntries(s).map((kv) => ({ slide: s.id, source: kv.source, key: kv.key, value: kv.value })));
  const undo = groupSets(removed);
  return { forward, undo };
}
