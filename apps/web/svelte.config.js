import adapter from "@sveltejs/adapter-static";
import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";

/** @type {import('@sveltejs/kit').Config} */
const config = {
  preprocess: vitePreprocess(),
  kit: {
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
  },
};

export default config;
