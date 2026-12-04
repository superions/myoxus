import { defineConfig } from "vitest/config";

import { createDecoratorTransform } from "../../../../build/scripts/test/vite-decorator-transform.mjs";

export default defineConfig({
  plugins: [createDecoratorTransform()],
  root: import.meta.dirname,
  oxc: {
    jsx: { runtime: "automatic" },
    target: "es2018",
  },
  test: {
    // Family runtimes form an intentional circular binding graph with
    // `families/runtime/registry.ts`; keep per-file isolation while running
    // on Vitest 5's threads pool and filesystem module cache.
    pool: "threads",
    fsModuleCache: true,
    environment: "happy-dom",
    setupFiles: ["./vitest.setup.ts"],
  },
});
