// The front page's way in: Sign in while the site has accounts
// (docs/view-only.md, "Accounts"), My projects for someone signed in.

/** Where the button goes and what it says, from what `/api/v1/server`
 * answered; null on a site without accounts. */
export function wayIn(server) {
  if (server?.sign_in_url) return { href: `${server.sign_in_url}&next=${encodeURIComponent("/app/")}`, text: "Sign in" };
  // The accounts server's own answer, which the Worker gives only to people
  // it knows; a visitor's says `anonymous`.
  if (server?.public_site && !server.anonymous) return { href: "/app/#/projects", text: "My projects" };
  return null;
}

/** Show it on the link `a`. */
export async function offer(a) {
  const to = wayIn(await fetch("/api/v1/server").then((r) => (r.ok ? r.json() : null)).catch(() => null));
  if (!to) return;
  a.href = to.href;
  a.textContent = to.text;
  a.hidden = false;
}
