// Put into the head of every page of the site by stamp.mjs, ahead of all
// other scripts. In a browser that is not to be counted it stops both
// counts (docs/view-only.md, "Leaving a browser out"); elsewhere it does
// nothing. Not counted: a browser told so on /privacy/ or by opening
// /privacy/#do-not-count, and one driven by a program (our tests).
(() => {
  let off = navigator.webdriver === true;
  try {
    // Before anything on this page can count it.
    if (location.pathname.startsWith("/privacy") && location.hash === "#do-not-count") localStorage.setItem("patina.usage", "off");
    off ||= localStorage.getItem("patina.usage") === "off";
  } catch {
    // The browser keeps nothing for this site.
  }
  if (!off) return;
  window.patinaNotCounted = true;

  // Cloudflare Web Analytics: its script is added to the end of the page on
  // the way here, from another site, so let only this site's scripts run.
  const csp = document.createElement("meta");
  csp.httpEquiv = "Content-Security-Policy";
  csp.content = "script-src 'self' 'unsafe-inline' 'unsafe-eval' blob: data:";
  document.head.append(csp);

  // What the Worker counts itself (slides opened, close-ups): tell it.
  const send = window.fetch;
  window.fetch = function (input, init) {
    const url = new URL(input instanceof Request ? input.url : input, document.baseURI);
    if (url.origin !== location.origin || !url.pathname.startsWith("/api/")) return send.call(window, input, init);
    const request = new Request(input, init);
    request.headers.set("x-patina-not-counted", "1");
    return send.call(window, request);
  };
})();
