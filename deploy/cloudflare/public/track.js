// Usage counts for this site: which slides people open and how
// (src/usage.js in the Worker says what is kept). No cookies, no storage,
// no visitor id; nothing is sent when the browser asks not to be tracked.

const off =
  navigator.globalPrivacyControl === true ||
  navigator.doNotTrack === "1" ||
  window.doNotTrack === "1" ||
  !navigator.sendBeacon;
const sent = new Set();

/** Count `event` (one of src/usage.js EVENTS) with project, slide, where, detail. */
export function track(event, data = {}) {
  if (off) return;
  try {
    const body = JSON.stringify({ event, ...data });
    navigator.sendBeacon("/api/v1/events", new Blob([body], { type: "application/json" }));
  } catch {
    // Counting must never get in the way.
  }
}

/** As `track`, at most once per page for the same event and key. */
export function trackOnce(event, key, data = {}) {
  const k = `${event}\n${key}`;
  if (sent.has(k)) return;
  sent.add(k);
  track(event, data);
}
