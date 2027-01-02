// Which of a patient's CTs a finding can be looked for on, and what to call
// them: by how long before or after they were taken, never by a date.

const DAY = 86400000;
const at = (date) => Date.UTC(date.slice(0, 4), date.slice(4, 6) - 1, date.slice(6, 8));

/// Days from the scan `a` to the scan `b`, or null where a date is missing.
export const daysBetween = (a, b) => (a?.date && b?.date ? Math.round((at(b.date) - at(a.date)) / DAY) : null);

/// "84 days later", "1 day earlier", "the same day", or null.
export function interval(a, b) {
  const d = daysBetween(a, b);
  if (d === null) return null;
  if (!d) return "the same day";
  const n = Math.abs(d);
  return `${n.toLocaleString("en")} day${n === 1 ? "" : "s"} ${d > 0 ? "later" : "earlier"}`;
}

/// Scans in the order they were taken; those with no date keep theirs, last.
export const inTime = (scans) => scans.toSorted((a, b) => (a.date ?? "9").localeCompare(b.date ?? "9"));

/// Whether the scans can be numbered by when they were taken: all have a
/// date, and no two the same.
export const dated = (scans) => scans.every((s) => s.date) && new Set(scans.map((s) => s.date)).size === scans.length;

const isCt = (s) => s.key.startsWith("study:") && s.label.split("/").includes("CT");
/// A mark an outline can be carried from: one a person drew on a CT in the
/// project's archive.
export const canStart = (m) => m.on === "scan" && m.scan.startsWith("study:") && !m.slide && !m.carried;

/// The CTs to look for a finding on, from its outline on the scan `from`:
/// those it isn't marked on yet, the next one first, then the rest forward
/// in time and back. Those with no date come last.
export function targets(finding, from, scans) {
  if (!from || !isCt(from)) return [];
  const marked = new Set(finding.marks.filter((m) => m.on === "scan").map((m) => m.scan));
  const order = (s) => {
    const d = daysBetween(from, s);
    return d === null ? Infinity : d >= 0 ? d : 1e6 - d;
  };
  return scans.filter((s) => s !== from && isCt(s) && !marked.has(s.key)).sort((a, b) => order(a) - order(b) || 0);
}
