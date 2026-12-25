// Puts not-counted.js into the head of every page under a folder: the last
// step of laying out the site, so the docs and the viewer have it too.
//
//   node scripts/stamp.mjs public
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const MARK = '<script id="not-counted">';

/** `html` with `script` first in its head, after the character set (which
 * must come early); unchanged if it is there already. */
export function stamp(html, script) {
  if (html.includes(MARK)) return html;
  const at = /<meta\s+charset=[^>]*>/i.exec(html) ?? /<head[^>]*>/i.exec(html);
  if (!at) return null;
  const end = at.index + at[0].length;
  return `${html.slice(0, end)}\n${MARK}\n${script.trim()}\n</script>${html.slice(end)}`;
}

export function stampAll(dir) {
  const script = readFileSync(new URL("./not-counted.js", import.meta.url), "utf8");
  let n = 0;
  for (const f of readdirSync(dir, { recursive: true })) {
    if (!f.endsWith(".html")) continue;
    const path = join(dir, f);
    const html = readFileSync(path, "utf8");
    const done = stamp(html, script);
    // A fragment another page loads has no head, and nothing is counted in it.
    if (done === null) {
      console.log(`no head in ${f}, left as it is`);
      continue;
    }
    if (done !== html) writeFileSync(path, done);
    n++;
  }
  return n;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const n = stampAll(process.argv[2]);
  if (!n) throw new Error(`no pages in ${process.argv[2]}`);
  console.log(`${n} pages can be left out of the counts`);
}
