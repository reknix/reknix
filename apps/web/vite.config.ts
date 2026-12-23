import adapter from "@sveltejs/adapter-static";
import { sveltekit } from "@sveltejs/kit/vite";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [
    sveltekit({
      // The Rust server embeds the `build` folder (apps/api/src/web.rs) and sends
      // the compressed copies as they are.
      adapter: adapter({ precompress: true }),
      // The admin key is in this page, so only our own scripts may run in it.
      csp: {
        directives: {
          "default-src": ["self"],
          "style-src": ["self", "unsafe-inline"],
          "object-src": ["none"],
          "base-uri": ["none"],
          "form-action": ["self"],
        },
      },
    }),
  ],
  // `make dev-web` talks to the API started by `make dev-api`.
  server: { proxy: { "/api": "http://localhost:8080" } },
});
