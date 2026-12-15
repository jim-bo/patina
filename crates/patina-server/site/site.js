// Patina's site pages. No inline scripts: the pages' Content-Security-Policy
// allows scripts from this server only.
(function () {
  // `patina serve` printed /#sign-in=CODE before the viewer moved to /app/.
  // The code is in the fragment, which never reaches the server, so the
  // forward happens here.
  function forward() {
    if (location.pathname === "/" && location.hash.indexOf("#sign-in=") === 0) {
      location.replace("/app/" + location.hash);
    }
  }
  forward();
  // A link pasted into a tab already showing this page changes only the
  // fragment, which does not load the page again.
  addEventListener("hashchange", forward);
})();
