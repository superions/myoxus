import { defineConfig } from "vitest/config";
import { createDecoratorTransform } from "../../build/scripts/test/vite-decorator-transform.mjs";
import { findIsolatedSpecFiles } from "../../build/scripts/test/vitest-isolation-partition.mjs";

const isolatedSpecs = findIsolatedSpecFiles(import.meta.dirname, [
  "src/__tests__",
]);

export default defineConfig({
  plugins: [createDecoratorTransform()],
  oxc: {
    target: "es2018",
  },
  test: {
    pool: "threads",
    fsModuleCache: true,
    globalSetup: "../scripts/vitest-global.js",
    projects: [
      {
        extends: true,
        test: {
          name: "canvas-runtime",
          isolate: false,
          include: ["src/__tests__/**/*.unit.spec.ts"],
          exclude: ["**/node_modules", "**/dist", ...isolatedSpecs],
        },
      },
      ...(isolatedSpecs.length > 0
        ? [
            {
              extends: true,
              test: {
                name: "canvas-runtime-isolated",
                isolate: true,
                include: isolatedSpecs,
              },
            },
          ]
        : []),
    ],
    testTimeout: 1000,
    coverage: {
      provider: "istanbul",
      reporter: ["lcov"],
      reportsDirectory: "../.coverage/myoxus-canvas-runtime",
    },
    onConsoleLog(log, type) {
      if (
        log.includes("lit.dev/msg/dev-mode") ||
        log.includes(
          `KaTeX doesn't work in quirks mode. Make sure your website has a suitable doctype.`,
        )
      ) {
        return false;
      }
      console.warn(`Unexpected ${type} log`, log);
      throw new Error(log);
    },
    environment: "happy-dom",
  },
});
