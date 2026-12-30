// Apply the gene(s) from a link to a Xenium slide, retrying on transient
// failures (for example during a deploy rollover) while the slide is still
// open (#744).
const DEFAULT_DELAYS = [400, 1200];

export async function applyGeneLink({
  names,
  hasGene,
  apply,
  active = () => true,
  wait = (ms) => new Promise((r) => setTimeout(r, ms)),
  delays = DEFAULT_DELAYS,
}) {
  const found = await Promise.all(names.map((g) => hasGene(g).catch(() => true)));
  let colors = names.map((_, i) => i).filter((i) => found[i]);
  if (!colors.length) colors = [names.findIndex(Boolean)];
  const [by, ...rest] = colors.map((i) => names[i]);
  if (!by) return;
  const args = rest.length ? { by, with: rest, colors } : { by };
  let lastError;
  for (let i = 0; i <= delays.length; i++) {
    if (!active()) return;
    try {
      await apply(args);
      return;
    } catch (e) {
      lastError = e;
      if (i < delays.length && active()) await wait(delays[i]);
    }
  }
  throw lastError;
}
