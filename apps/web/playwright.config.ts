import { defineConfig } from "@playwright/test";

// Needs a running server that serves the built dashboard, with ADMIN_KEY=read and
// at least one game that has events. CI does this; `bun test` does not run these.
export default defineConfig({
  testDir: "e2e",
  testMatch: "*.e2e.ts",
  // Inside an ignored folder.
  outputDir: ".svelte-kit/test-results",
  use: { baseURL: process.env.E2E_URL ?? "http://localhost:8080" },
});
