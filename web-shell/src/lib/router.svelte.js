// Hash routes, so the server needs no rewrite rules:
//   #/                                  Home
//   #/projects/P                        a project's slides
//   #/projects/P/slides/S[?view=x,y,z]  the viewer
export const route = $state({ name: "home", project: null, slide: null, view: null });

function parse() {
  const [path, query] = location.hash.replace(/^#/, "").split("?");
  const parts = path.split("/").filter(Boolean).map(decodeURIComponent);
  const q = new URLSearchParams(query || "");
  const view = (q.get("view") || "").split(",").map(Number);
  route.view = view.length === 3 && view.every(Number.isFinite) ? view : null;
  route.project = parts[0] === "projects" ? parts[1] ?? null : null;
  route.slide = parts[2] === "slides" ? parts[3] ?? null : null;
  route.name = route.slide ? "viewer" : route.project ? "project" : "home";
}

export const href = {
  home: () => "#/",
  project: (p) => `#/projects/${encodeURIComponent(p)}`,
  slide: (p, s) => `#/projects/${encodeURIComponent(p)}/slides/${encodeURIComponent(s)}`,
};

/// Keep the view in the address without a history entry per pan.
export function replaceView(view) {
  const base = location.hash.split("?")[0];
  const v = view.map((n, i) => (i < 2 ? Math.round(n) : Number(n.toPrecision(4)))).join(",");
  history.replaceState(null, "", `${location.pathname}${base}?view=${v}`);
}

addEventListener("hashchange", parse);
parse();
