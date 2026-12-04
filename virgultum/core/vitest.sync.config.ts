import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    pool: "threads",
    fsModuleCache: true,
    isolate: false,
    include: ["src/sync/__tests__/**/*.unit.spec.ts"],
    testTimeout: 500,
    coverage: {
      provider: "istanbul", // or 'c8'
      reporter: ["lcov"],
      reportsDirectory: "../../.coverage/sync",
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
    restoreMocks: true,
  },
});
