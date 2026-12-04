import { fileURLToPath } from "node:url";

import { defineConfig } from "vitest/config";

export default defineConfig({
  root: fileURLToPath(new URL(".", import.meta.url)),
  test: {
    pool: "threads",
    fsModuleCache: true,
    isolate: false,
    include: ["tests/**/*.unit.spec.ts"],
    environment: "node",
  },
});
