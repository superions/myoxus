// SPDX-License-Identifier: AGPL-3.0-or-later
import { createWriteStream } from "node:fs";
import { rm } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import path from "node:path";

const origin = "https://git.blume29.de";
export const base = `${origin}/api/v1/repos/myoxus/myoxus`;
const token = process.env.ARTIFACT_TOKEN;
if (!token) throw new Error("ARTIFACT_TOKEN is required");
const headers = { Authorization: `token ${token}` };
delete process.env.ARTIFACT_TOKEN;
export async function api(url) {
  if (!url.startsWith(base + "/actions/"))
    throw new Error("Unexpected Forgejo request");
  const response = await fetch(url, {
    headers,
    redirect: "error",
    signal: AbortSignal.timeout(30000),
  });
  if (!response.ok) throw new Error(`Fixture API ${response.status}`);
  return response.json();
}

// The authenticated URL comes only from the canonical repository. All
// consumers validate their own source run and content before using the bytes.
export async function downloadArtifact(run, artifactName, root) {
  const artifacts = await api(`${base}/actions/runs/${run}/artifacts`);
  const matching = artifacts.filter(
    (artifact) => artifact.name === artifactName && !artifact.expired,
  );
  if (matching.length !== 1)
    throw new Error("Expected one retained channel fixture");
  const url = new URL(matching[0].archive_download_url);
  const { id, size_in_bytes: expectedSize } = matching[0];
  if (
    !Number.isSafeInteger(id) ||
    id < 1 ||
    url.href !== `${base}/actions/artifacts/${id}/zip` ||
    !Number.isSafeInteger(expectedSize) ||
    expectedSize <= 0
  )
    throw new Error("Non-canonical fixture archive");
  let response = await fetch(url, {
    headers,
    redirect: "manual",
    signal: AbortSignal.timeout(600000),
  });
  if ([301, 302, 303, 307, 308].includes(response.status)) {
    const location = response.headers.get("location");
    if (!location) throw new Error("Fixture redirect has no target");
    const target = new URL(location, url);
    if (target.origin !== url.origin || target.username || target.password)
      throw new Error("Unsafe fixture redirect");
    // Forward no credentials, including across a same-origin redirect.
    response = await fetch(target, {
      redirect: "error",
      signal: AbortSignal.timeout(600000),
    });
  }
  if (!response.ok) throw new Error(`Fixture download ${response.status}`);

  const archive = path.join(root, "fixture.zip");
  const destination = path.join(root, "payload");
  try {
    await pipeline(
      Readable.fromWeb(response.body),
      async function* (source) {
        let size = 0;
        for await (const chunk of source) {
          size += chunk.length;
          if (size > expectedSize) throw new Error("Oversized fixture archive");
          yield chunk;
        }
        if (size !== expectedSize) throw new Error("Truncated fixture archive");
      },
      createWriteStream(archive, { flags: "wx" }),
    );
    execFileSync(
      process.platform === "win32"
        ? "powershell"
        : process.platform === "darwin"
          ? "ditto"
          : "unzip",
      process.platform === "win32"
        ? [
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$ErrorActionPreference='Stop'; Expand-Archive -LiteralPath $env:MYOXUS_FIXTURE_ARCHIVE -DestinationPath $env:MYOXUS_FIXTURE_DESTINATION -Force",
          ]
        : process.platform === "darwin"
          ? ["-x", "-k", archive, destination]
          : ["-q", archive, "-d", destination],
      {
        stdio: "inherit",
        timeout: 600_000,
        env: {
          ...process.env,
          MYOXUS_FIXTURE_ARCHIVE: archive,
          MYOXUS_FIXTURE_DESTINATION: destination,
        },
      },
    );

    return { destination, id };
  } finally {
    await rm(archive, { force: true });
  }
}
