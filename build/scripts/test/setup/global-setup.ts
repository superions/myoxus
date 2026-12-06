// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Computes static Vitest BUILD_CONFIG once in the main Vitest process instead
// of importing @myoxus-tools/utils/workspace and reading 49 workspace
// package.json files inside every isolated test file.

import { getBuildConfig } from "@myoxus-tools/utils/build-config";
import { Workspace } from "@myoxus-tools/utils/workspace";

const PROVIDED_CONFIG_KEY = Symbol.for("myoxus.vitest.providedBuildConfig");

export default function setup(project: {
  provide: (key: string, value: unknown) => void;
}) {
  const host = globalThis as unknown as Record<symbol, unknown>;
  if (!host[PROVIDED_CONFIG_KEY]) {
    const workspace = new Workspace();
    host[PROVIDED_CONFIG_KEY] = {
      ...getBuildConfig(workspace.getPackage("@myoxus/web"), {
        mode: "development",
        channel: "stable",
      }),
      // Unit tests need development feature flags, but not the global debug logger.
      // Leaving debug enabled makes Vitest emit massive vite-node traces and can
      // turn rebuild gates into apparent hangs while they buffer stderr.
      debug: false,
    };
  }
  project.provide("myoxusTestBuildConfig", host[PROVIDED_CONFIG_KEY]);
}
