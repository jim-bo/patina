// Filtering a list by picked values: values of one group are alternatives,
// and all groups must hold, as in the desktop's Data catalog
// (crates/patina-catalog/src/search.rs).

/// Every word of `words` is somewhere in `text`, with or without its hyphens
/// (Ki67 finds Ki-67).
export function matches(text, words) {
  const t = `${text} ${text.replaceAll("-", "")}`.toLowerCase();
  return words.toLowerCase().split(/\s+/).every((w) => t.includes(w));
}

const holds = (item, picked, except) =>
  Object.entries(picked).every(([key, values]) => key === except || !values.length || values.some((v) => item.has[key]?.includes(v) || item.published?.[key] === v));

/// The `items` ({ text, has: { key: [values] }, published? }) that fit. The
/// `published` word of a key fits too: links made before the filters had shared
/// terms name it.
export const filtered = (items, words, picked) => items.filter((i) => holds(i, picked) && matches(i.text, words));

/// For each group key, `[value, count]`, most first: how many items would
/// show with that value picked. A picked value stays in the list at 0.
export function counted(items, words, picked, keys) {
  const found = items.filter((i) => matches(i.text, words));
  return Object.fromEntries(keys.map((key) => {
    const n = new Map((picked[key] ?? []).map((v) => [v, 0]));
    for (const i of found) if (holds(i, picked, key)) for (const v of new Set(i.has[key])) n.set(v, (n.get(v) ?? 0) + 1);
    return [key, [...n].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))];
  }));
}

/// The picked values in an address's query, and back.
export function readPicked(query, keys) {
  const q = new URLSearchParams(query);
  return Object.fromEntries(keys.map((k) => [k, q.getAll(k)]));
}

export function writePicked(words, picked) {
  const q = new URLSearchParams();
  if (words.trim()) q.set("q", words);
  for (const [k, values] of Object.entries(picked)) for (const v of values) q.append(k, v);
  return q.toString();
}
