#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later

import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";

const origin = process.env.MYOXUS_FORGEJO_URL ?? "https://git.blume29.de";
const repository = "/api/v1/repos/myoxus/myoxus";
const WORKFLOW = "release-linux.yml";
const RECOVERY_WORKFLOW = "recover-container-release.yml";
const NATIVE_RECOVERY_WORKFLOW = "recover-native-packages.yml";
const GITHUB_RELEASE_WORKFLOW = "publish-github-release.yml";
export const RELEASE_TARGETS = ["all", "containers", "packages", "deb", "rpm"];
const failed = new Set([
  "failure",
  "failed",
  "cancelled",
  "canceled",
  "timed_out",
]);
const active = new Set(["queued", "waiting", "running", "in_progress"]);

function parsePayload(value) {
  if (!value) return null;
  if (typeof value === "object") return value;
  try {
    return JSON.parse(value);
  } catch {
    return null;
  }
}

export function buildDispatchInputs(target, version) {
  if (!RELEASE_TARGETS.includes(target)) {
    throw new Error(
      `Unsupported release target '${target}'; expected one of ${RELEASE_TARGETS.join(", ")}`,
    );
  }
  const includesContainers = target === "all" || target === "containers";
  return {
    release_target: target,
    server_version: version,
    frontend_version: includesContainers ? version : "",
    build_server: "true",
    build_frontends: includesContainers ? "true" : "false",
    publish_containers: includesContainers ? "true" : "false",
  };
}

// Rerunning a prerequisite also reruns its dependants. Select only the earliest
// failed tier; never rerun successful sibling images or separately queue jobs
// that Forgejo will already restart as dependants.
export function selectRetryJobs(jobs, component) {
  const candidates = jobs.filter((job) => failed.has(job.status));
  const preflight = candidates.filter(
    (job) => job.name === "Container preflight",
  );
  if (preflight.length) return preflight;

  const isSourcePrep = (job) =>
    job.name === "Prepare public source correspondence";
  const isServerCompile = (job) => job.name === "Compile server binaries";
  const isServerImage = (job) => job.name === "Server image";
  const isFrontendBuild = (job) =>
    /^Frontend images?(?:$|[- (])/.test(job.name);

  // Earliest parallel tier after preflight: source correspondence + Rust compile.
  const firstTier = candidates.filter((job) => {
    if (isSourcePrep(job)) return true;
    if (component === "frontends") return false;
    return isServerCompile(job);
  });
  if (firstTier.length) return firstTier;

  const ownsBuild = (job) =>
    component === "server"
      ? isServerImage(job)
      : component === "frontends"
        ? isFrontendBuild(job)
        : isServerImage(job) || isFrontendBuild(job);

  // Forgejo can resume only the first dependent child after a failed
  // prerequisite. A selected, still-skipped sibling needs its own native retry.
  const preflightPassed = jobs.some(
    (p) => p.name === "Container preflight" && p.status === "success",
  );
  const builds = jobs.filter(
    (job) =>
      ownsBuild(job) &&
      (failed.has(job.status) ||
        (component &&
          component !== "all" &&
          job.status === "skipped" &&
          preflightPassed)),
  );
  if (builds.length) return builds;

  const midTier = candidates.filter((job) => {
    if (component === "frontends") {
      return job.name === "Accept and promote container images";
    }
    return (
      job.name === "Accept and promote container images" ||
      job.name === "Native server packages"
    );
  });
  if (midTier.length) return midTier;

  const installTier = candidates.filter((job) =>
    /^Install native server /.test(job.name),
  );
  if (installTier.length) return installTier;

  return candidates.filter(
    (job) => job.name === "Retain accepted server packages for publication",
  );
}

function nativePackageFormatsForTarget(target) {
  if (target === "all" || target === "packages") return "all";
  if (target === "deb" || target === "rpm") return target;
  throw new Error(
    `Unsupported native package target '${target}'; expected packages, deb, or rpm`,
  );
}

function packageFormatsSatisfyTarget(formats, target) {
  if (!formats) return false;
  if (target === "all" || target === "packages") return formats === "all";
  if (target === "deb") return formats === "all" || formats === "deb";
  if (target === "rpm") return formats === "all" || formats === "rpm";
  return false;
}

function matchesReleaseRun(run, { tag, revision, target, notBefore = 0 }) {
  if (run.workflow_id !== WORKFLOW || run.commit_sha !== revision) return false;
  if (![tag, `refs/tags/${tag}`].includes(run.prettyref)) return false;
  if (target) {
    const payload = parsePayload(run.event_payload);
    const runTarget = payload?.inputs?.release_target ?? "";
    if (runTarget !== target) return false;
  }
  if (notBefore) {
    const created = Date.parse(run.created ?? run.created_at ?? "");
    if (!Number.isFinite(created) || created < notBefore) return false;
  }
  return true;
}

function matchesNativeRecoveryRun(
  run,
  { version, revision, target, notBefore = 0 },
) {
  if (run.workflow_id !== NATIVE_RECOVERY_WORKFLOW) return false;
  const payload = parsePayload(run.event_payload);
  const inputs = payload?.inputs;
  if (inputs?.version !== version || inputs?.source_revision !== revision)
    return false;
  if (
    target &&
    !packageFormatsSatisfyTarget(inputs?.package_formats || "all", target)
  ) {
    return false;
  }
  if (notBefore) {
    const created = Date.parse(run.created ?? run.created_at ?? "");
    if (!Number.isFinite(created) || created < notBefore) return false;
  }
  return true;
}

function matchesGithubReleaseRun(
  run,
  { version, nativePackages, notBefore = 0 },
) {
  if (run.workflow_id !== GITHUB_RELEASE_WORKFLOW) return false;
  const payload = parsePayload(run.event_payload);
  const inputs = payload?.inputs;
  if (inputs?.mode !== "release" || inputs?.version !== version) return false;
  if (nativePackages && (inputs?.native_packages || "all") !== nativePackages) {
    return false;
  }
  if (notBefore) {
    const created = Date.parse(run.created ?? run.created_at ?? "");
    if (!Number.isFinite(created) || created < notBefore) return false;
  }
  return true;
}

function githubNativePackagesForTarget(target) {
  if (target === "all") return "all";
  if (target === "containers" || target === "none") return "none";
  if (target === "deb" || target === "rpm") return target;
  throw new Error(
    `Unsupported GitHub release target '${target}'; expected all, containers, deb, rpm, or none`,
  );
}

async function listWorkflowRuns(request, { workflowId, revision, tag, ref }) {
  const query = new URLSearchParams({
    workflow_id: workflowId,
    limit: "50",
  });
  if (revision) query.set("head_sha", revision);
  if (tag) query.set("ref", `refs/tags/${tag}`);
  else if (ref) query.set("ref", `refs/heads/${ref}`);
  const data = await request(`${repository}/actions/runs?${query}`);
  return (data.workflow_runs ?? []).sort(
    (left, right) => Number(right.id) - Number(left.id),
  );
}

async function fetchRunJobs(request, runId) {
  const data = await request(`${repository}/actions/runs/${runId}/jobs`);
  return Array.isArray(data) ? data : (data.jobs ?? []);
}

async function showRun(request, label, value) {
  const jobs = await fetchRunJobs(request, value.id);
  const payload = parsePayload(value.event_payload);
  const targetNote = payload?.inputs?.release_target
    ? ` [target=${payload.inputs.release_target}]`
    : "";
  console.log(
    `${label} (${value.workflow_id}${targetNote}): ${value.status} — ${value.html_url}`,
  );
  for (const job of jobs) {
    console.log(
      `  ${String(job.status).padEnd(10)} ${job.name} (job ${job.id}, attempt ${job.attempt})`,
    );
  }
  return jobs;
}

export async function runContainerOperation(args, request) {
  const [operation, scope, version, revision, ref = "wip", extraNotes = ""] =
    args;
  const validOps = [
    "status",
    "retry",
    "publish",
    "dispatch",
    "wait",
    "verify-native",
    "recover-packages",
    "wait-recover-packages",
    "publish-github",
    "wait-github",
  ];
  if (
    !validOps.includes(operation) ||
    !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(version ?? "") ||
    !/^[0-9a-f]{40}$/.test(revision ?? "")
  ) {
    throw new Error(
      "Expected status|retry|publish|dispatch|wait|verify-native|publish-github|wait-github <component|target> <version> <full-release-sha> [workflow-ref]",
    );
  }

  if (operation === "publish-github") {
    const nativePackages = githubNativePackagesForTarget(scope);
    const notes =
      extraNotes.trim() ||
      `Myoxus ${version} self-hosting release (OCI containers, AI agent plugins${nativePackages === "none" ? "" : ", native Linux server packages"}).`;
    const existingRuns = await listWorkflowRuns(request, {
      workflowId: GITHUB_RELEASE_WORKFLOW,
      ref,
    });
    const reusable = existingRuns.find(
      (run) =>
        matchesGithubReleaseRun(run, { version, nativePackages }) &&
        active.has(String(run.status).toLowerCase()),
    );
    if (reusable) {
      console.log(
        `Reusing active ${GITHUB_RELEASE_WORKFLOW} run ${reusable.id} for v${version} [native_packages=${nativePackages}] — ${reusable.html_url}`,
      );
      return reusable;
    }
    const dispatchedAt = Date.now() - 5_000;
    const result = await request(
      `${repository}/actions/workflows/${GITHUB_RELEASE_WORKFLOW}/dispatches?return_run_info=true`,
      {
        ref,
        inputs: {
          mode: "release",
          version,
          notes,
          native_packages: nativePackages,
        },
      },
    );
    let run = result?.id ? result : (result?.workflow_run ?? null);
    for (let attempt = 0; !run?.id && attempt < 15; attempt += 1) {
      const runs = await listWorkflowRuns(request, {
        workflowId: GITHUB_RELEASE_WORKFLOW,
        ref,
      });
      run = runs.find((candidate) =>
        matchesGithubReleaseRun(candidate, {
          version,
          nativePackages,
          notBefore: dispatchedAt,
        }),
      );
      if (!run?.id) await delay(2_000);
    }
    if (!run?.id) {
      throw new Error(
        `Dispatched ${GITHUB_RELEASE_WORKFLOW} for v${version} [native_packages=${nativePackages}], but Forgejo returned no run ID.`,
      );
    }
    console.log(
      `Dispatched ${GITHUB_RELEASE_WORKFLOW} run ${run.id} for v${version} [native_packages=${nativePackages}] (no build; copies accepted bytes to GitHub & GHCR) — ${run.html_url ?? `${origin}/myoxus/myoxus/actions/runs/${run.id}`}`,
    );
    return run;
  }

  if (operation === "wait-github") {
    const nativePackages = githubNativePackagesForTarget(scope);
    const pollSeconds = Number(process.env.MYOXUS_RELEASE_POLL_SECONDS ?? "15");
    const timeoutSeconds = Number(
      process.env.MYOXUS_RELEASE_TIMEOUT_SECONDS ?? "3600",
    );
    const deadline = Date.now() + timeoutSeconds * 1000;
    const runs = await listWorkflowRuns(request, {
      workflowId: GITHUB_RELEASE_WORKFLOW,
      ref,
    });
    const run = runs.find((candidate) =>
      matchesGithubReleaseRun(candidate, { version, nativePackages }),
    );
    if (!run) {
      throw new Error(
        `No matching ${GITHUB_RELEASE_WORKFLOW} run for v${version} [native_packages=${nativePackages}].`,
      );
    }
    const seenStates = new Map();
    while (true) {
      const current = await request(`${repository}/actions/runs/${run.id}`);
      const jobs = await fetchRunJobs(request, run.id);
      for (const job of jobs) {
        const previous = seenStates.get(job.name);
        if (previous !== job.status) {
          seenStates.set(job.name, job.status);
          console.log(
            `  [run ${run.id}] ${job.name}: ${previous ? `${previous} -> ` : ""}${job.status}`,
          );
        }
      }
      const status = String(current.status ?? "").toLowerCase();
      if (status === "success") {
        console.log(
          `GitHub Release & GHCR publication run ${run.id} succeeded for v${version} — ${current.html_url}`,
        );
        return current;
      }
      if (failed.has(status)) {
        const failedJobs = jobs
          .filter((job) => failed.has(job.status))
          .map((job) => `${job.name} (job ${job.id})`)
          .join(", ");
        throw new Error(
          `GitHub Release & GHCR publication run ${run.id} ended in '${status}'${failedJobs ? `: ${failedJobs}` : ""} — ${current.html_url}. Retry without rebuilding: build/scripts/release/release.sh publish-github ${version}`,
        );
      }
      if (Date.now() >= deadline) {
        throw new Error(
          `Timed out waiting for ${GITHUB_RELEASE_WORKFLOW} run ${run.id} after ${timeoutSeconds}s — ${current.html_url}`,
        );
      }
      await delay(pollSeconds * 1000);
    }
  }

  if (operation === "publish") {
    if (!["server", "frontends"].includes(scope)) {
      throw new Error("publish requires component server or frontends");
    }
    // The workflow code comes from the maintained branch; it resolves product
    // source independently from the existing immutable component release tag.
    const result = await request(
      `${repository}/actions/workflows/${RECOVERY_WORKFLOW}/dispatches`,
      {
        ref,
        inputs: { component: scope, version, source_revision: revision },
      },
    );
    console.log(
      `Publish-only ${scope} ${version} requested (source ${revision}). No build permitted.`,
    );
    if (result?.html_url) console.log(result.html_url);
    return;
  }

  if (operation === "recover-packages") {
    const packageFormats = nativePackageFormatsForTarget(scope);
    const existingRuns = await listWorkflowRuns(request, {
      workflowId: NATIVE_RECOVERY_WORKFLOW,
      ref,
    });
    const reusable = existingRuns.find(
      (run) =>
        matchesNativeRecoveryRun(run, {
          version,
          revision,
          target: scope,
        }) && active.has(String(run.status).toLowerCase()),
    );
    if (reusable) {
      console.log(
        `Reusing active ${NATIVE_RECOVERY_WORKFLOW} run ${reusable.id} for server-v${version} [formats=${packageFormats}] — ${reusable.html_url}`,
      );
      return reusable;
    }
    const dispatchedAt = Date.now() - 5_000;
    const result = await request(
      `${repository}/actions/workflows/${NATIVE_RECOVERY_WORKFLOW}/dispatches?return_run_info=true`,
      {
        ref,
        inputs: {
          version,
          source_revision: revision,
          package_formats: packageFormats,
        },
      },
    );
    let run = result?.id ? result : (result?.workflow_run ?? null);
    for (let attempt = 0; !run?.id && attempt < 15; attempt += 1) {
      const runs = await listWorkflowRuns(request, {
        workflowId: NATIVE_RECOVERY_WORKFLOW,
        ref,
      });
      run = runs.find((candidate) =>
        matchesNativeRecoveryRun(candidate, {
          version,
          revision,
          target: scope,
          notBefore: dispatchedAt,
        }),
      );
      if (!run?.id) await delay(2_000);
    }
    if (!run?.id) {
      throw new Error(
        `Dispatched ${NATIVE_RECOVERY_WORKFLOW} for server-v${version} [formats=${packageFormats}], but Forgejo returned no run ID.`,
      );
    }
    console.log(
      `Dispatched ${NATIVE_RECOVERY_WORKFLOW} run ${run.id} for server-v${version} [formats=${packageFormats}] (no container build, no Rust compile) — ${run.html_url ?? `${origin}/myoxus/myoxus/actions/runs/${run.id}`}`,
    );
    return run;
  }

  if (operation === "wait-recover-packages") {
    const packageFormats = nativePackageFormatsForTarget(scope);
    const pollSeconds = Number(process.env.MYOXUS_RELEASE_POLL_SECONDS ?? "20");
    const timeoutSeconds = Number(
      process.env.MYOXUS_RELEASE_TIMEOUT_SECONDS ?? "3600",
    );
    const deadline = Date.now() + timeoutSeconds * 1000;
    const runs = await listWorkflowRuns(request, {
      workflowId: NATIVE_RECOVERY_WORKFLOW,
      ref,
    });
    const run = runs.find((candidate) =>
      matchesNativeRecoveryRun(candidate, {
        version,
        revision,
        target: scope,
      }),
    );
    if (!run) {
      throw new Error(
        `No matching ${NATIVE_RECOVERY_WORKFLOW} run for server-v${version} (${revision}) [formats=${packageFormats}].`,
      );
    }
    const seenStates = new Map();
    while (true) {
      const current = await request(`${repository}/actions/runs/${run.id}`);
      const jobs = await fetchRunJobs(request, run.id);
      for (const job of jobs) {
        const previous = seenStates.get(job.name);
        if (previous !== job.status) {
          seenStates.set(job.name, job.status);
          console.log(
            `  [run ${run.id}] ${job.name}: ${previous ? `${previous} -> ` : ""}${job.status}`,
          );
        }
      }
      const status = String(current.status ?? "").toLowerCase();
      if (status === "success") {
        console.log(
          `Native package recovery run ${run.id} succeeded [formats=${packageFormats}] — ${current.html_url}`,
        );
        return current;
      }
      if (failed.has(status)) {
        const failedJobs = jobs
          .filter((job) => failed.has(job.status))
          .map((job) => `${job.name} (job ${job.id})`)
          .join(", ");
        throw new Error(
          `Native package recovery run ${run.id} ended in '${status}'${failedJobs ? `: ${failedJobs}` : ""} — ${current.html_url}`,
        );
      }
      if (Date.now() >= deadline) {
        throw new Error(
          `Timed out waiting for native package recovery run ${run.id} after ${timeoutSeconds}s — ${current.html_url}`,
        );
      }
      await delay(pollSeconds * 1000);
    }
  }

  if (operation === "dispatch") {
    const target = scope;
    const inputs = buildDispatchInputs(target, version);
    const tag = `server-v${version}`;
    const existingRuns = await listWorkflowRuns(request, {
      workflowId: WORKFLOW,
      revision,
      tag,
    });
    const reusable = existingRuns.find(
      (run) =>
        matchesReleaseRun(run, { tag, revision, target }) &&
        active.has(String(run.status).toLowerCase()),
    );
    if (reusable) {
      console.log(
        `Reusing active ${WORKFLOW} run ${reusable.id} for ${tag} [target=${target}] — ${reusable.html_url}`,
      );
      return reusable;
    }
    const dispatchedAt = Date.now() - 5_000;
    const result = await request(
      `${repository}/actions/workflows/${WORKFLOW}/dispatches?return_run_info=true`,
      {
        ref: tag,
        inputs,
      },
    );
    let run = result?.id ? result : (result?.workflow_run ?? null);
    for (let attempt = 0; !run?.id && attempt < 15; attempt += 1) {
      const runs = await listWorkflowRuns(request, {
        workflowId: WORKFLOW,
        revision,
        tag,
      });
      run = runs.find((candidate) =>
        matchesReleaseRun(candidate, {
          tag,
          revision,
          target,
          notBefore: dispatchedAt,
        }),
      );
      if (!run?.id) await delay(2_000);
    }
    if (!run?.id) {
      throw new Error(
        `Dispatched ${WORKFLOW} for ${tag} [target=${target}], but Forgejo returned no run ID.`,
      );
    }
    console.log(
      `Dispatched ${WORKFLOW} run ${run.id} for ${tag} [target=${target}] — ${run.html_url ?? `${origin}/myoxus/myoxus/actions/runs/${run.id}`}`,
    );
    return run;
  }

  if (operation === "wait" || operation === "verify-native") {
    const target = scope;
    if (!RELEASE_TARGETS.includes(target)) {
      throw new Error(
        `Unsupported release target '${target}'; expected one of ${RELEASE_TARGETS.join(", ")}`,
      );
    }
    const tag = `server-v${version}`;
    const pollSeconds = Number(process.env.MYOXUS_RELEASE_POLL_SECONDS ?? "20");
    const timeoutSeconds = Number(
      process.env.MYOXUS_RELEASE_TIMEOUT_SECONDS ?? "7200",
    );
    const deadline = Date.now() + timeoutSeconds * 1000;

    const findMatchingRun = async () => {
      const runs = await listWorkflowRuns(request, {
        workflowId: WORKFLOW,
        revision,
        tag,
      });
      const releaseCandidates = runs.filter((candidate) => {
        if (matchesReleaseRun(candidate, { tag, revision, target }))
          return true;
        if (operation !== "verify-native") return false;
        if (target === "deb" || target === "rpm") {
          return (
            matchesReleaseRun(candidate, {
              tag,
              revision,
              target: "packages",
            }) || matchesReleaseRun(candidate, { tag, revision, target: "all" })
          );
        }
        if (target === "packages") {
          return matchesReleaseRun(candidate, { tag, revision, target: "all" });
        }
        return false;
      });
      if (operation !== "verify-native") {
        return releaseCandidates[0] ?? null;
      }
      const recoveryRuns = await listWorkflowRuns(request, {
        workflowId: NATIVE_RECOVERY_WORKFLOW,
        ref,
      });
      const recoveryCandidates = recoveryRuns.filter((candidate) =>
        matchesNativeRecoveryRun(candidate, { version, revision, target }),
      );
      const combined = [...releaseCandidates, ...recoveryCandidates].sort(
        (left, right) => Number(right.id) - Number(left.id),
      );
      return (
        combined.find(
          (candidate) => String(candidate.status).toLowerCase() === "success",
        ) ??
        combined[0] ??
        null
      );
    };

    let run = await findMatchingRun();
    if (!run) {
      throw new Error(
        `No matching ${WORKFLOW} or ${NATIVE_RECOVERY_WORKFLOW} run for ${tag} (${revision}) with target '${target}'.`,
      );
    }

    if (operation === "verify-native") {
      const jobs = await showRun(request, `${target} ${version}`, run);
      if (String(run.status).toLowerCase() !== "success") {
        throw new Error(
          `Native package run ${run.id} is '${run.status}', not 'success'.`,
        );
      }
      const retain = jobs.find(
        (job) => job.name === "Retain accepted server packages for publication",
      );
      if (!retain || retain.status !== "success") {
        throw new Error(
          `Native server packages were not accepted in run ${run.id}.`,
        );
      }
      return run;
    }

    const seenStates = new Map();
    while (true) {
      const current = await request(`${repository}/actions/runs/${run.id}`);
      const jobs = await fetchRunJobs(request, run.id);
      for (const job of jobs) {
        const previous = seenStates.get(job.name);
        if (previous !== job.status) {
          seenStates.set(job.name, job.status);
          console.log(
            `  [run ${run.id}] ${job.name}: ${previous ? `${previous} -> ` : ""}${job.status}`,
          );
        }
      }
      const status = String(current.status ?? "").toLowerCase();
      if (status === "success") {
        console.log(
          `Release workflow run ${run.id} succeeded [target=${target}] — ${current.html_url}`,
        );
        return current;
      }
      if (failed.has(status)) {
        const failedJobs = jobs
          .filter((job) => failed.has(job.status))
          .map((job) => `${job.name} (job ${job.id})`)
          .join(", ");
        throw new Error(
          `Release workflow run ${run.id} ended in '${status}'${failedJobs ? `: ${failedJobs}` : ""} — ${current.html_url}. Retry with: build/scripts/release/release-containers.sh retry ${version}`,
        );
      }
      if (Date.now() >= deadline) {
        throw new Error(
          `Timed out waiting for release workflow run ${run.id} after ${timeoutSeconds}s — ${current.html_url}`,
        );
      }
      await delay(pollSeconds * 1000);
    }
  }

  if (!["all", "server", "frontends"].includes(scope)) {
    throw new Error(
      `${operation} requires component all, server, or frontends (got '${scope}')`,
    );
  }
  const tag =
    scope === "frontends" ? `frontends-v${version}` : `server-v${version}`;
  let runs = await listWorkflowRuns(request, {
    workflowId: WORKFLOW,
    revision,
    tag,
  });
  let run = runs.find((candidate) =>
    matchesReleaseRun(candidate, { tag, revision }),
  );
  // Unified dispatches live on server-v<version>; fall back to it when checking
  // or retrying frontends for a unified run.
  if (!run && scope === "frontends") {
    const unifiedTag = `server-v${version}`;
    const unifiedRuns = await listWorkflowRuns(request, {
      workflowId: WORKFLOW,
      revision,
      tag: unifiedTag,
    });
    run = unifiedRuns.find((candidate) =>
      matchesReleaseRun(candidate, { tag: unifiedTag, revision }),
    );
  }

  if (operation === "status") {
    if (run) await showRun(request, `${scope} ${version}`, run);
    const recoveryRuns = await listWorkflowRuns(request, {
      workflowId: RECOVERY_WORKFLOW,
      ref,
    });
    const recovery = recoveryRuns.find((value) => {
      const payload = parsePayload(value.event_payload);
      return (
        value.workflow_id === RECOVERY_WORKFLOW &&
        (scope === "all" || payload?.inputs?.component === scope) &&
        payload?.inputs?.version === version &&
        payload?.inputs?.source_revision === revision
      );
    });
    if (recovery) await showRun(request, `${scope} ${version}`, recovery);
    const nativeRecoveryRuns = await listWorkflowRuns(request, {
      workflowId: NATIVE_RECOVERY_WORKFLOW,
      ref,
    });
    const nativeRecovery = nativeRecoveryRuns.find((value) =>
      matchesNativeRecoveryRun(value, { version, revision }),
    );
    if (nativeRecovery) {
      await showRun(request, `native-recovery ${version}`, nativeRecovery);
    }
    const githubReleaseRuns = await listWorkflowRuns(request, {
      workflowId: GITHUB_RELEASE_WORKFLOW,
      ref,
    });
    const githubRelease = githubReleaseRuns.find((value) =>
      matchesGithubReleaseRun(value, { version }),
    );
    if (githubRelease) {
      await showRun(request, `github-release ${version}`, githubRelease);
    }
    if (!run && !recovery && !nativeRecovery && !githubRelease) {
      throw new Error(
        `No matching release or recovery run for ${tag} at ${revision}.`,
      );
    }
    return;
  }

  // retry
  if (!run) {
    throw new Error(
      `No matching release run for ${tag} at ${revision}; no tags changed.`,
    );
  }
  const jobs = await showRun(request, `${scope} ${version}`, run);
  const selected = selectRetryJobs(jobs, scope);
  if (!selected.length) {
    throw new Error(
      "No failed release job to resume; use verify for published artifacts or publish-only for upload recovery.",
    );
  }
  for (const job of selected) {
    await request(`${repository}/actions/jobs/${job.id}/rerun`, {});
    console.log(
      `Native job retry requested: ${job.name} (${job.id}); dependent jobs are resumed by Forgejo.`,
    );
  }
}

async function main() {
  const token = process.env.MYOXUS_FORGEJO_TOKEN;
  delete process.env.MYOXUS_FORGEJO_TOKEN;
  if (!token) {
    throw new Error(
      "MYOXUS_FORGEJO_TOKEN is required; use the repository temporary-token wrapper.",
    );
  }
  await runContainerOperation(process.argv.slice(2), async (path, body) => {
    const url = new URL(path, origin);
    const response = await fetch(url, {
      method: body === undefined ? "GET" : "POST",
      headers: {
        Authorization: `token ${token}`,
        Accept: "application/json",
        "Content-Type": "application/json",
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      redirect: "manual",
      signal: AbortSignal.timeout(30_000),
    });
    if (!response.ok) {
      throw new Error(
        `Forgejo ${url.pathname} returned HTTP ${response.status}; read back status before retrying an uncertain mutation.`,
      );
    }
    return response.status === 204 ? null : response.json();
  });
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
