// SPDX-License-Identifier: AGPL-3.0-or-later
import { createHash } from "node:crypto";
import { appendFileSync } from "node:fs";

// Bind a producer to preflight independently of artifact names and local paths.
export function runDigest(env) {
  const identity = [
    env.GITHUB_REPOSITORY,
    env.GITHUB_RUN_ID,
    env.GITHUB_RUN_NUMBER,
    env.GITHUB_SHA,
    env.MYOXUS_RELEASE_VERSION,
    env.BUILD_TYPE,
  ];
  if (identity.some((value) => !value?.trim()))
    throw new Error("Missing desktop run identity");
  return createHash("sha256").update(JSON.stringify(identity)).digest("hex");
}

if (import.meta.main) {
  const digest = runDigest(process.env);
  if (process.argv[2] === "--emit") {
    appendFileSync(process.env.GITHUB_OUTPUT, "digest=" + digest + "\n");
  } else if (process.env.PREFLIGHT_DIGEST !== digest) {
    throw new Error("Desktop run identity differs from preflight");
  }
}
