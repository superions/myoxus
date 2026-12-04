import { defineConfig } from "vitest/config";
import { createDecoratorTransform } from "../../../../build/scripts/test/vite-decorator-transform.mjs";

export default defineConfig({
  plugins: [createDecoratorTransform()],
  oxc: { jsx: { runtime: "automatic" }, target: "es2018" },
  test: {
    pool: "threads",
    fsModuleCache: true,
    isolate: false,
    environment: "happy-dom",
  },
});
