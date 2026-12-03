#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { spawn } from "node:child_process";
import { createSign } from "node:crypto";
import { pathToFileURL } from "node:url";

const API_ORIGIN = "https://api.github.com";
const ENV_NAME = /^[A-Z][A-Z0-9_]*$/;
const NUMERIC_ID = /^[1-9]\d*$/;
const REPO_NAME = /^[A-Za-z0-9_.-]+$/;
const PERMISSION_ENTRY = /^([a-z_]+):(read|write)$/;

function base64Url(input) {
  return Buffer.from(input)
    .toString("base64")
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replace(/=+$/g, "");
}

export function normalizePrivateKey(raw) {
  if (typeof raw !== "string" || !raw.trim()) {
    throw new Error("MYOXUS_GITHUB_APP_PRIVATE_KEY is empty");
  }
  const trimmed = raw.trim();
  const normalized = trimmed.includes("-----BEGIN ")
    ? trimmed
        .replaceAll("\\r\\n", "\n")
        .replaceAll("\\n", "\n")
        .replaceAll("\r\n", "\n")
    : Buffer.from(trimmed.replace(/\s+/g, ""), "base64")
        .toString("utf8")
        .replaceAll("\r\n", "\n")
        .trim();
  if (
    !normalized.startsWith("-----BEGIN ") ||
    !normalized.includes("PRIVATE KEY-----") ||
    !normalized.endsWith("-----")
  ) {
    throw new Error(
      "MYOXUS_GITHUB_APP_PRIVATE_KEY must be a PEM or base64-encoded PEM private key",
    );
  }
  return `${normalized}\n`;
}

export function createAppJwt(
  appId,
  privateKeyPem,
  nowSeconds = Math.floor(Date.now() / 1000),
) {
  if (!NUMERIC_ID.test(String(appId ?? ""))) {
    throw new Error("MYOXUS_GITHUB_APP_ID must be a positive numeric App ID");
  }
  const header = base64Url(JSON.stringify({ alg: "RS256", typ: "JWT" }));
  const payload = base64Url(
    JSON.stringify({
      iat: nowSeconds - 60,
      exp: nowSeconds + 540,
      iss: String(appId),
    }),
  );
  const signingInput = `${header}.${payload}`;
  const signer = createSign("RSA-SHA256");
  signer.update(signingInput);
  signer.end();
  const signature = base64Url(signer.sign(privateKeyPem));
  return `${signingInput}.${signature}`;
}

export function parsePermissions(spec) {
  if (!spec) return undefined;
  const permissions = {};
  for (const part of spec.split(",")) {
    const entry = part.trim();
    if (!entry) continue;
    const match = entry.match(PERMISSION_ENTRY);
    if (!match) {
      throw new Error(`Invalid GitHub App permission entry: ${entry}`);
    }
    permissions[match[1]] = match[2];
  }
  return Object.keys(permissions).length ? permissions : undefined;
}

export async function resolveGithubToken({
  env = process.env,
  repository = "myoxus",
  permissions,
  fetchImpl = fetch,
  nowSeconds,
} = {}) {
  if (!REPO_NAME.test(repository)) {
    throw new Error(`Invalid GitHub repository name: ${repository}`);
  }
  const appId = env.MYOXUS_GITHUB_APP_ID?.trim() ?? "";
  const installationId = env.MYOXUS_GITHUB_APP_INSTALLATION_ID?.trim() ?? "";
  const privateKeyRaw = env.MYOXUS_GITHUB_APP_PRIVATE_KEY?.trim() ?? "";
  const fallbackToken = env.MYOXUS_GITHUB_TOKEN?.trim() ?? "";

  const configuredAppFields = [appId, installationId, privateKeyRaw].filter(
    Boolean,
  ).length;
  if (configuredAppFields > 0 && configuredAppFields < 3) {
    throw new Error(
      "Incomplete GitHub App configuration: MYOXUS_GITHUB_APP_ID, MYOXUS_GITHUB_APP_INSTALLATION_ID and MYOXUS_GITHUB_APP_PRIVATE_KEY must all be set together",
    );
  }

  if (configuredAppFields === 3) {
    if (!NUMERIC_ID.test(installationId)) {
      throw new Error(
        "MYOXUS_GITHUB_APP_INSTALLATION_ID must be a positive numeric installation ID",
      );
    }
    const privateKeyPem = normalizePrivateKey(privateKeyRaw);
    const jwt = createAppJwt(appId, privateKeyPem, nowSeconds);
    const body = {
      repositories: [repository],
      ...(permissions ? { permissions } : {}),
    };
    const response = await fetchImpl(
      `${API_ORIGIN}/app/installations/${installationId}/access_tokens`,
      {
        method: "POST",
        redirect: "error",
        signal: AbortSignal.timeout(30_000),
        headers: {
          Accept: "application/vnd.github+json",
          Authorization: `Bearer ${jwt}`,
          "Content-Type": "application/json",
          "User-Agent": "Myoxus-github-app-auth",
          "X-GitHub-Api-Version": "2022-11-28",
        },
        body: JSON.stringify(body),
      },
    );
    if (!response.ok) {
      throw new Error(
        `GitHub App installation token exchange failed: HTTP ${response.status}`,
      );
    }
    const payload = await response.json();
    const token = payload?.token;
    if (typeof token !== "string" || token.length < 16 || /\s/.test(token)) {
      throw new Error("GitHub App returned an invalid installation token");
    }
    return {
      token,
      source: "github-app",
      revoke: async () => {
        try {
          const revokeResponse = await fetchImpl(
            `${API_ORIGIN}/installation/token`,
            {
              method: "DELETE",
              redirect: "error",
              signal: AbortSignal.timeout(15_000),
              headers: {
                Accept: "application/vnd.github+json",
                Authorization: `Bearer ${token}`,
                "User-Agent": "Myoxus-github-app-auth",
                "X-GitHub-Api-Version": "2022-11-28",
              },
            },
          );
          if (revokeResponse.status !== 204 && revokeResponse.status !== 401) {
            console.error(
              `Warning: GitHub App token revocation returned HTTP ${revokeResponse.status}`,
            );
          }
        } catch {
          console.error("Warning: GitHub App token revocation request failed");
        }
      },
    };
  }

  if (fallbackToken.length >= 16 && !/\s/.test(fallbackToken)) {
    return {
      token: fallbackToken,
      source: "fallback-token",
      revoke: async () => {},
    };
  }

  throw new Error(
    "GitHub credentials are required: configure MYOXUS_GITHUB_APP_* secrets or MYOXUS_GITHUB_TOKEN",
  );
}

export function buildChildEnv(baseEnv, targetEnv, token) {
  if (!ENV_NAME.test(targetEnv ?? "")) {
    throw new Error(`Invalid target environment variable name: ${targetEnv}`);
  }
  const childEnv = { ...baseEnv };
  delete childEnv.MYOXUS_GITHUB_APP_ID;
  delete childEnv.MYOXUS_GITHUB_APP_INSTALLATION_ID;
  delete childEnv.MYOXUS_GITHUB_APP_PRIVATE_KEY;
  delete childEnv.MYOXUS_GITHUB_TOKEN;
  childEnv[targetEnv] = token;
  return childEnv;
}

function parseCliArgs(argv) {
  let targetEnv = "";
  let permissionsSpec = "";
  let repository = "myoxus";
  let i = 0;
  while (i < argv.length) {
    const arg = argv[i];
    if (arg === "--") {
      i += 1;
      break;
    }
    if (arg === "--env" && i + 1 < argv.length) {
      targetEnv = argv[i + 1];
      i += 2;
      continue;
    }
    if (arg === "--permissions" && i + 1 < argv.length) {
      permissionsSpec = argv[i + 1];
      i += 2;
      continue;
    }
    if (arg === "--repository" && i + 1 < argv.length) {
      repository = argv[i + 1];
      i += 2;
      continue;
    }
    throw new Error(`Unknown option: ${arg}`);
  }
  const command = argv.slice(i);
  if (!ENV_NAME.test(targetEnv) || !command.length) {
    throw new Error(
      "Usage: with-github-token.mjs --env <VAR> [--permissions k:v,...] [--repository name] -- <command> [args...]",
    );
  }
  return {
    targetEnv,
    permissions: parsePermissions(permissionsSpec),
    repository,
    command,
  };
}

async function runCli(argv) {
  const { targetEnv, permissions, repository, command } = parseCliArgs(argv);
  const resolved = await resolveGithubToken({
    env: process.env,
    repository,
    permissions,
  });
  if (
    resolved.source === "github-app" &&
    (process.env.GITHUB_ACTIONS === "true" ||
      process.env.FORGEJO_ACTIONS === "true")
  ) {
    process.stdout.write(`::add-mask::${resolved.token}\n`);
  }
  const childEnv = buildChildEnv(process.env, targetEnv, resolved.token);
  let exitCode = 1;
  try {
    exitCode = await new Promise((resolve, reject) => {
      const child = spawn(command[0], command.slice(1), {
        env: childEnv,
        stdio: "inherit",
      });
      const forward = (signal) => {
        if (!child.killed) child.kill(signal);
      };
      process.on("SIGINT", forward);
      process.on("SIGTERM", forward);
      child.on("error", (error) => {
        process.off("SIGINT", forward);
        process.off("SIGTERM", forward);
        reject(error);
      });
      child.on("close", (code, signal) => {
        process.off("SIGINT", forward);
        process.off("SIGTERM", forward);
        if (code !== null) resolve(code);
        else resolve(signal ? 1 : 0);
      });
    });
  } finally {
    await resolved.revoke();
  }
  process.exitCode = exitCode;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  await runCli(process.argv.slice(2));
}
