import { setupGlobal } from "@myoxus/env/global";
import { inject } from "vitest";

const BUILD_CONFIG_CACHE_KEY = Symbol.for("myoxus.vitest.staticBuildConfig");

function resolveBaseBuildConfig(): Record<string, unknown> {
  const proc = process as unknown as Record<
    symbol,
    Record<string, unknown> | undefined
  >;
  if (proc[BUILD_CONFIG_CACHE_KEY]) {
    return proc[BUILD_CONFIG_CACHE_KEY];
  }
  const injected = inject("myoxusTestBuildConfig" as never) as
    Record<string, unknown> | undefined;
  if (!injected) {
    throw new Error(
      "myoxusTestBuildConfig was not provided; register build/scripts/test/setup/global-setup.ts in Vitest globalSetup.",
    );
  }
  proc[BUILD_CONFIG_CACHE_KEY] = injected;
  return injected;
}

// Give every test file its own fresh mutable clone while avoiding per-file
// Workspace construction and 49 package.json disk reads.
globalThis.BUILD_CONFIG = structuredClone(
  resolveBaseBuildConfig(),
) as typeof globalThis.BUILD_CONFIG;

if (typeof window !== "undefined") {
  window.location.search = "?prefixUrl=http://127.0.0.1:3010/";
}

setupGlobal();
