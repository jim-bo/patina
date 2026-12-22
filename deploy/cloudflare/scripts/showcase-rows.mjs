// Reading showcase.tsv, and checking that the links it promises hold
// (used by showcase.mjs; no server needed, so the tests cover it).

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

/** The rows of showcase.tsv; its header describes the columns. */
export function readRows(text) {
  const names = new Map(); // project id -> name
  const ids = new Map(); // project name -> id
  return text
    .split("\n")
    .filter((l) => l.trim() && !l.startsWith("#"))
    .map((l) => {
      const [dataset, project, id = "", filter = "", slides = "", layers = "", annotations = "", description = ""] = l
        .split("\t")
        .map((c) => c.trim());
      if (!UUID.test(id)) throw new Error(`showcase.tsv: ${project}: "${id}" is not a project id (a lower-case UUID)`);
      if ((names.get(id) ?? project) !== project || (ids.get(project) ?? id) !== id) {
        throw new Error(`showcase.tsv: ${project}: a project has one name and one id in all its rows`);
      }
      names.set(id, project);
      ids.set(project, id);
      const links = slides
        .split(",")
        .filter((s) => s.trim())
        .map((s) => {
          const at = s.indexOf("=");
          if (at < 1) throw new Error(`showcase.tsv: ${project}: slides are id=name, not "${s}"`);
          return { id: s.slice(0, at).trim(), name: s.slice(at + 1).trim() };
        });
      return { dataset, project, id, filter, links, layers, annotations, description };
    });
}

/** What would break links to one project: `rows` are its rows, `slides` the
 * slides it got. Empty when every slide has the id listed for it. */
export function linkProblems(rows, slides) {
  const listed = new Map(rows.flatMap((r) => r.links).map((l) => [l.id, l.name]));
  const got = new Map(slides.map((s) => [String(s.id), s.name]));
  const out = [];
  for (const [id, name] of listed) {
    if (got.get(id) !== name) out.push(`slide ${id} should be ${name} but is ${got.get(id) ?? "missing"}; links to it would break`);
  }
  for (const [id, name] of got) {
    if (!listed.has(id)) out.push(`slide ${id}=${name} is not in showcase.tsv's slides column; add it so its link is kept`);
  }
  return out;
}
