import { mount } from "svelte";
import "./lib/typed.js";
import "./app.css";
import "./viewer.css";
import App from "./App.svelte";

// A thumbnail the server has none of shows as its dark frame, not as a
// broken-image icon.
addEventListener(
  "error",
  (e) => {
    if (e.target instanceof HTMLImageElement) e.target.style.visibility = "hidden";
  },
  true,
);

const styled = () => getComputedStyle(document.documentElement).getPropertyValue("--styled") !== "";

/// Said without the styles, which are what is missing.
function unstyled(target) {
  document.documentElement.style.cssText = "background:#1b1b1b;color:#e6e6e6;font:16px/1.5 system-ui,sans-serif";
  const box = document.createElement("main");
  box.style.cssText = "max-width:26em;margin:20vh auto 0;padding:0 20px";
  box.setAttribute("role", "alert");
  const h = document.createElement("h1");
  h.style.cssText = "font-size:20px";
  h.textContent = "Patina didn't load completely";
  const p = document.createElement("p");
  p.textContent = "A part of the page is missing. The connection may have dropped, or the site may just have been updated.";
  const again = document.createElement("button");
  again.style.cssText = "min-height:44px;padding:8px 18px;border:0;border-radius:8px;background:#2d5a9e;color:#fff;font:inherit;font-weight:600;cursor:pointer";
  again.textContent = "Load it again";
  again.addEventListener("click", () => location.reload());
  box.append(h, p, again);
  target.append(box);
}

/// The page without its styles can't be used, so it isn't started then.
async function start() {
  const target = document.getElementById("app");
  // Every stylesheet has arrived or failed once the page is loaded.
  if (!styled() && document.readyState !== "complete") await new Promise((done) => addEventListener("load", done, { once: true }));
  if (styled()) mount(App, { target });
  else unstyled(target);
}
start();
