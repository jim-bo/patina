// Human-readable names for cell measurement columns: µm² instead of µm^2,
// and clear compartment labels (Nucleus, Cytoplasm, Cell, Membrane).

const PART = /^(Cell|Nucleus|Cytoplasm|Membrane): (.)(?=(.?))/;
const bare = (n) => n.replace(PART, "$2");
// "Cell area", but "Nucleus DAPI mean" and "Nucleus DAB OD mean".
const whole = (_, part, first, second) =>
  `${part} ${/[a-z]/.test(second) ? first.toLowerCase() : first}`;

function listOf(all) {
  return (all ?? []).map((m) => (typeof m === "string" ? m : m.name));
}

/// A measurement's name as people write it: µm² for the µm^2 of the file,
/// and its compartment where another measurement shares the same bare name.
export function formatColumnName(c, all = []) {
  if (!c) return "";
  const names = listOf(all);
  const twice = names.some((n) => n !== c && bare(n) === bare(c));
  return (twice ? c.replace(PART, whole) : bare(c)).replace("^2", "²");
}

/// Label for a cell plot axis menu: always names the compartment when the
/// measurement has one, and drops a trailing "mean" only if that keeps every
/// entry in the menu distinct.
export function plotColumnName(c, all = []) {
  if (!c) return "";
  const label = (n) => n.replace(PART, whole).replace("^2", "²");
  const full = label(c);
  const short = full.replace(/ mean$/, "");
  if (short === full) return full;
  const names = listOf(all);
  const clash = names.some((n) => n !== c && label(n).replace(/ mean$/, "") === short);
  return clash ? full : short;
}
