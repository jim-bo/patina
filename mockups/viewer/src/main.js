import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";
import { load } from "./lib/state.svelte.js";
const el = document.getElementById("app");
load().then(() => { el.textContent = ""; mount(App, { target: el }); })
  .catch((e) => { el.textContent = `The mockup could not load its slides: ${e.message}`; });
