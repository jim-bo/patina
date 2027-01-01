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

/// For each group key, `[value, count, all]`: how many items would show with
/// that value picked, and with nothing picked. Most of `all` first, so that a
/// pick changes counts and never what is under the next tap; a value that no
/// longer fits stays, at 0.
export function counted(items, words, picked, keys) {
  const found = items.filter((i) => matches(i.text, words));
  return Object.fromEntries(keys.map((key) => {
    const n = new Map((picked[key] ?? []).map((v) => [v, [0, 0]]));
    for (const i of found) {
      const fits = holds(i, picked, key);
      for (const v of new Set(i.has[key])) {
        const c = n.get(v) ?? [0, 0];
        n.set(v, [c[0] + (fits ? 1 : 0), c[1] + 1]);
      }
    }
    // By code point, as scripts/catalog.py sorts the lists of a dataset.
    return [key, [...n].map(([v, c]) => [v, ...c]).sort((a, b) => b[2] - a[2] || (a[0] < b[0] ? -1 : 1))];
  }));
}

/// Of the values picked among the datasets, those that slides of `dataset`
/// carry, as its page's query. The rest would leave that page empty.
export function carried(dataset, picked) {
  const has = { organ: dataset.organs, stain: dataset.methods };
  return writePicked("", Object.fromEntries(Object.entries(has).map(([k, values]) =>
    [k, (picked[k] ?? []).filter((v) => values.includes(v) && !dataset.not_on_slides?.includes(v))])));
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
