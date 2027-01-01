// Numbers as the patients' pages write them.

/// Rounded to read, not to calculate with.
export const num = (n) => (n && Math.abs(n) < 0.1 ? String(Number(n.toPrecision(3))) : Number(n.toFixed(Math.abs(n) < 10 ? 2 : 1)).toLocaleString("en"));

const DECIMAL = /^[+-]?\d*\.(\d+)(?:e[+-]?\d+)?$/i;
const places = (text) => DECIMAL.exec(text.trim())?.[1].length ?? 0;

/// What a table that Patina measured says: a number with more decimals than
/// anyone reads is rounded as in the list of patients. Words, versions and
/// ids stay as they are.
export const measuredText = (text) => (places(text) > 2 ? num(Number(text)) : text);

/// What someone else published stays as they wrote it, but for what a
/// computer's arithmetic left behind: 12.340000000000001 is 12.34 (#1128).
export function publishedText(text) {
  if (places(text) < 12) return text;
  const near = String(Number(Number(text).toPrecision(12)));
  return places(near) < places(text) - 5 ? near : text;
}
