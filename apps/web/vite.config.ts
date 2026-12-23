import { sveltekit } from "@sveltejs/kit/vite";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [sveltekit()],
  // `make dev-web` talks to the API started by `make dev-api`.
  server: { proxy: { "/api": "http://localhost:8080" } },
});
