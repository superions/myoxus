import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    name: "tools-utils",
    pool: "threads",
    fsModuleCache: true,
    isolate: false,
    environment: "node",
    include: ["tools/utils/src/**/*.spec.ts"],
  },
});
