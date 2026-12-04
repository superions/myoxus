import { defineConfig } from "vitest/config";
import { findIsolatedSpecFiles } from "../../build/scripts/test/vitest-isolation-partition.mjs";

const isolatedSpecs = findIsolatedSpecFiles(import.meta.dirname, [
  "src/primitives/__tests__",
]);

export default defineConfig({
  test: {
    pool: "threads",
    fsModuleCache: true,
    projects: [
      {
        extends: true,
        test: {
          name: "virgultum-primitives",
          isolate: false,
          include: ["src/primitives/__tests__/**/*.unit.spec.ts"],
          exclude: ["**/node_modules", "**/dist", ...isolatedSpecs],
        },
      },
      ...(isolatedSpecs.length > 0
        ? [
            {
              extends: true,
              test: {
                name: "virgultum-primitives-isolated",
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
      reportsDirectory: "../../.coverage/global",
    },
    /**
     * Custom handler for console.log in tests.
     *
     * Return `false` to ignore the log.
     */
    onConsoleLog(log, type) {
      console.warn(`Unexpected ${type} log`, log);
      throw new Error(log);
    },
  },
});
