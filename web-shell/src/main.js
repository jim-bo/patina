import { mount } from "svelte";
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

mount(App, { target: document.getElementById("app") });
