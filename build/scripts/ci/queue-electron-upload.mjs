// SPDX-License-Identifier: AGPL-3.0-or-later
import { setTimeout as sleep } from "node:timers/promises";

// Forgejo 17 enumerates every v4 chunk in a run before filtering by artifact.
// A concurrent finalizer can delete a chunk mid-walk. Only order the final
// upload steps, never the independent builds or native tests preceding them.
export function uploadOwner(jobs) {
  const waiting = [];
  for (const job of jobs) {
    if (job.status !== "running") continue;
    const queue = job.steps.find(
      (step) => step.name === "Queue Electron upload",
    );
    if (queue?.status === "success") return job.id;
    if (queue?.status === "running") {
      const started = Date.parse(queue.started);
      if (!Number.isFinite(started))
        throw new Error("Missing upload start time");
      waiting.push({ id: job.id, started });
    }
  }
  return waiting.sort((a, b) => a.started - b.started || a.id - b.id)[0]?.id;
}

async function main() {
  const {
    GITHUB_RUN_ID: run,
    UPLOAD_JOB: name,
    ARTIFACT_TOKEN: token,
  } = process.env;
  if (!token || !name || !/^[1-9][0-9]*$/.test(run))
    throw new Error("Missing Forgejo upload context");
  const get = async (path) => {
    const response = await fetch(
      "https://git.blume29.de/api/v1/repos/myoxus/myoxus/actions/" + path,
      {
        headers: { Authorization: "token " + token },
        redirect: "error",
        signal: AbortSignal.timeout(30000),
      },
    );
    if (!response.ok) throw new Error("Upload queue API: " + response.status);
    return response.json();
  };
  // Step changes reach the Jobs API asynchronously. Require a second
  // consistent observation before releasing the runner to the pinned action.
  let admitted = false;
  const deadline = Date.now() + 15 * 60 * 1000;
  while (true) {
    const running = (await get(`runs/${run}/jobs`)).filter(
      (job) => job.status === "running",
    );
    const self = running.filter((job) => job.name === name);
    if (self.length !== 1)
      throw new Error("Upload job missing or ambiguous: " + name);
    const jobs = await Promise.all(running.map((job) => get("jobs/" + job.id)));
    const next = uploadOwner(jobs) === self[0].id;
    if (next && admitted) break;
    if (Date.now() >= deadline)
      throw new Error("Timed out waiting for preceding artifact upload");
    admitted = next;
    await sleep(next ? 3000 : 5000);
  }
  console.log("Ready for artifact transfer: " + name);
}

if (import.meta.main)
  main().catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
