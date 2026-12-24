// What an agent outlined on the open scan (series.marks, called as an
// agent). The viewer holds these only while the scan is open; a person who
// may add findings can keep one as a finding.
import { route } from "./router.svelte.js";
import { run } from "./viewer.svelte.js";
import { ui, act } from "./shell.svelte.js";
import { keep } from "./findings.svelte.js";

export const agentMarks = $state({ list: [], visible: true });

const show = (r) => Object.assign(agentMarks, { list: r?.marks ?? [], visible: r?.visible ?? true });

let asked = 0;
/// Read them, for the scan and change `key` names; none without one.
export async function readAgentMarks(key) {
  const mine = ++asked;
  if (!key) return show(null);
  // A viewer from before these has none.
  const r = await run("series.agent-marks").catch(() => null);
  if (mine === asked) show(r);
}

export const hideAgentMarks = () => act("series.agent-marks", { visible: !agentMarks.visible });
export const removeAgentMarks = (list) => act("series.agent-marks", { remove: list.map((m) => m.id) });

export function goToAgentMark(m) {
  if (ui.phone) ui.sheet = false;
  return act("series.show-mark", { id: m.id });
}

/// Make one a finding of the project, which is saved.
export async function keepAgentMark(m) {
  const { id, series, instance, slice, closed, points, spacing, name, color } = $state.snapshot(m);
  const kept = await keep(null, { on: "scan", scan: route.scan, series, instance, slice, closed, points, spacing }, { color, ...(name.trim() ? { name: name.trim().slice(0, 200) } : {}) });
  if (kept) await removeAgentMarks([{ id }]);
}
