import { defineConfig } from "vitest/config";
import { findIsolatedSpecFiles } from "../../build/scripts/test/vitest-isolation-partition.mjs";

const isolatedSpecs = findIsolatedSpecFiles(import.meta.dirname, [
  "src/store/__tests__",
]);

export default defineConfig({
  oxc: {
    target: "es2018",
  },
  test: {
    pool: "threads",
    fsModuleCache: true,
    projects: [
      {
        extends: true,
        test: {
          name: "virgultum-store",
          isolate: false,
          include: ["src/store/__tests__/**/*.unit.spec.ts"],
          exclude: ["**/node_modules", "**/dist", ...isolatedSpecs],
        },
      },
      ...(isolatedSpecs.length > 0
        ? [
            {
              extends: true,
              test: {
                name: "virgultum-store-isolated",
                isolate: true,
                include: isolatedSpecs,
              },
            },
          ]
        : []),
    ],
    testTimeout: 500,
    coverage: {
      provider: "istanbul", // or 'c8'
      reporter: ["lcov"],
      reportsDirectory: "../../.coverage/store",
    },
    /**
     * Custom handler for console.log in tests.
     *
     * Return `false` to ignore the log.
     */
    onConsoleLog(log, type) {
      if (log.includes("https://lit.dev/msg/dev-mode")) {
        return false;
      }
      console.warn(`Unexpected ${type} log`, log);
      throw new Error(log);
    },
  },
});
