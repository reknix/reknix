import adapter from "@sveltejs/adapter-static";
import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";

/** @type {import('@sveltejs/kit').Config} */
const config = {
  preprocess: vitePreprocess(),
  kit: {
    // The Rust server embeds the `build` folder (apps/api/src/web.rs).
    adapter: adapter(),
  },
};

export default config;
