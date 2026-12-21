// The HTML shell is served by Patina's server at /app/shell/, next to the
// wasm build at /app/. `npm run dev` proxies the API and the wasm build to
// a running `patina serve` (PATINA_ORIGIN, default http://127.0.0.1:7271).
import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

const origin = process.env.PATINA_ORIGIN || "http://127.0.0.1:7271";

export default defineConfig({
  base: "/app/shell/",
  plugins: [svelte()],
  build: { target: "es2022", outDir: "dist", emptyOutDir: true },
  server: {
    proxy: {
      "/api": { target: origin, ws: true },
      "^/app/(?!shell)": { target: origin },
      "/theme": { target: origin },
      "/sign-in": { target: origin },
    },
  },
});
