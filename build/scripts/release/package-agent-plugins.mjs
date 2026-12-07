#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Deterministic release packager for Myoxus agent plugins.
 *
 * Builds reproducible public ZIP archives and `.sha256` sidecars directly from
 * an explicit committed Git revision (never from a dirty working tree) using
 * positive allowlists for both targets:
 *
 * 1. `myoxus-antigravity-plugin-<version>.zip` + `.sha256`
 *    Assembled from `plugins/myoxus/` and validated via
 *    `agy plugin validate --strict <zip>`.
 * 2. `myoxus-codex-plugin-<version>.zip` + `.sha256`
 *    Assembled from `plugins/codex/{plugin.json,skills/setup/SKILL.md}` plus
 *    shared `plugins/myoxus/{skills/myoxus-documents/SKILL.md,skills/myoxus-okf-documentation/**,assets/logo.svg,LICENSE}`
 *    (explicitly excluding Antigravity's `plugin.json`, `mcp_config.json`, and
 *    `README.md`).
 *
 * Usage:
 *   node build/scripts/release/package-agent-plugins.mjs \
 *     --revision <commit-or-tag> \
 *     --output-dir <dir> \
 *     [--target antigravity|codex|all] \
 *     [--expected-version <semver>] \
 *     [--agy-bin <path>] \
 *     [--allow-missing-agy]
 */

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { deflateRawSync, inflateRawSync } from "node:zlib";

import { scanForSecrets } from "../ci/scan-public-source-secrets.mjs";
import { verifyPublicUrlOwnership } from "../ci/verify-public-url-ownership.mjs";

const SEMANTIC_VERSION = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const VALID_TARGETS = new Set(["antigravity", "codex", "all"]);
const REPO_ROOT = fileURLToPath(new URL("../../../", import.meta.url));

/** Positive allowlists: archive path -> source Git path. */
export const ANTIGRAVITY_ALLOWLIST = Object.freeze([
  ["LICENSE", "plugins/myoxus/LICENSE"],
  ["README.md", "plugins/myoxus/README.md"],
  ["assets/logo.svg", "plugins/myoxus/assets/logo.svg"],
  ["mcp_config.json", "plugins/myoxus/mcp_config.json"],
  ["plugin.json", "plugins/myoxus/plugin.json"],
  [
    "skills/myoxus-documents/SKILL.md",
    "plugins/myoxus/skills/myoxus-documents/SKILL.md",
  ],
  [
    "skills/myoxus-okf-documentation/SKILL.md",
    "plugins/myoxus/skills/myoxus-okf-documentation/SKILL.md",
  ],
  [
    "skills/myoxus-okf-documentation/references/native-formatting.md",
    "plugins/myoxus/skills/myoxus-okf-documentation/references/native-formatting.md",
  ],
  [
    "skills/myoxus-okf-documentation/references/okf-projection.md",
    "plugins/myoxus/skills/myoxus-okf-documentation/references/okf-projection.md",
  ],
  [
    "skills/myoxus-okf-documentation/references/okf-v03-reference.md",
    "plugins/myoxus/skills/myoxus-okf-documentation/references/okf-v03-reference.md",
  ],
]);

export const CODEX_ALLOWLIST = Object.freeze([
  ["LICENSE", "plugins/myoxus/LICENSE"],
  ["assets/logo.svg", "plugins/myoxus/assets/logo.svg"],
  ["plugin.json", "plugins/codex/plugin.json"],
  [
    "skills/myoxus-documents/SKILL.md",
    "plugins/myoxus/skills/myoxus-documents/SKILL.md",
  ],
  [
    "skills/myoxus-okf-documentation/SKILL.md",
    "plugins/myoxus/skills/myoxus-okf-documentation/SKILL.md",
  ],
  [
    "skills/myoxus-okf-documentation/references/native-formatting.md",
    "plugins/myoxus/skills/myoxus-okf-documentation/references/native-formatting.md",
  ],
  [
    "skills/myoxus-okf-documentation/references/okf-projection.md",
    "plugins/myoxus/skills/myoxus-okf-documentation/references/okf-projection.md",
  ],
  [
    "skills/myoxus-okf-documentation/references/okf-v03-reference.md",
    "plugins/myoxus/skills/myoxus-okf-documentation/references/okf-v03-reference.md",
  ],
  ["skills/setup/SKILL.md", "plugins/codex/skills/setup/SKILL.md"],
]);

const CODEX_FORBIDDEN_ENTRIES = new Set([
  "mcp_config.json",
  "mcp.json",
  ".mcp.json",
  ".app.json",
  "README.md",
  "hooks.json",
  "hooks/hooks.json",
]);

const FORBIDDEN_CONTENT_PATTERNS = [
  {
    name: "private-lan-ipv4",
    regex: /\b(?:192\.168\.\d+\.\d+|10\.\d+\.\d+\.\d+|127\.0\.0\.1)\b/,
  },
  {
    name: "internal-agents-or-todo-path",
    regex:
      /(?:^|[\s"'`(])(?:\.agents\/|\.codex\/|todo\/|learnings\/|docs\/dev\/)/,
  },
  {
    name: "auto-install-pipe-shell",
    regex: /\b(?:curl|wget)\b[^\n|]*\|\s*(?:ba)?sh\b/i,
  },
  {
    name: "private-commit-url",
    regex: /https?:\/\/[^\s"'`)>]*\/commit\/[0-9a-f]{7,40}/i,
  },
];

// ─── CRC32 + Deterministic PKZIP Writer / Reader ──────────────────────────────

const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i += 1) {
    let c = i;
    for (let k = 0; k < 8; k += 1) {
      c = (c & 1) === 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[i] = c >>> 0;
  }
  return table;
})();

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc = CRC32_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

/**
 * Convert a UTC Unix timestamp (seconds) into DOS time/date fields, clamped to
 * the PKZIP minimum epoch (1980-01-01 00:00:00 UTC) so outputs never drift
 * across timezones or runs.
 */
function unixSecondsToDosDateTimeUtc(unixSeconds) {
  const clampedMs = Math.max(unixSeconds, 315532800) * 1000;
  const date = new Date(clampedMs);
  const year = Math.min(Math.max(date.getUTCFullYear(), 1980), 2107);
  const month = date.getUTCMonth() + 1;
  const day = date.getUTCDate();
  const hours = date.getUTCHours();
  const minutes = date.getUTCMinutes();
  const seconds = Math.floor(date.getUTCSeconds() / 2);

  const dosTime = (hours << 11) | (minutes << 5) | seconds;
  const dosDate = ((year - 1980) << 9) | (month << 5) | day;
  return { dosTime, dosDate };
}

/**
 * Build a deterministic PKZIP archive from sorted `[archivePath, Buffer]` pairs.
 */
export function buildDeterministicZip(entries, unixTimestampSeconds) {
  const sorted = [...entries].sort(([a], [b]) =>
    Buffer.compare(Buffer.from(a, "utf8"), Buffer.from(b, "utf8")),
  );
  const { dosTime, dosDate } =
    unixSecondsToDosDateTimeUtc(unixTimestampSeconds);

  const localParts = [];
  const centralParts = [];
  let offset = 0;

  for (const [name, data] of sorted) {
    if (name.startsWith("/") || name.includes("..") || name.includes("\\")) {
      throw new Error(`Unsafe ZIP entry path: ${name}`);
    }
    const nameBytes = Buffer.from(name, "utf8");
    const checksum = crc32(data);
    const deflated = deflateRawSync(data, { level: 9 });
    const useDeflate = deflated.length < data.length;
    const method = useDeflate ? 8 : 0;
    const payload = useDeflate ? deflated : data;

    // Local File Header (30 bytes + filename)
    const localHeader = Buffer.alloc(30);
    localHeader.writeUInt32LE(0x04034b50, 0);
    localHeader.writeUInt16LE(20, 4); // version needed: 2.0
    localHeader.writeUInt16LE(0x0800, 6); // UTF-8 filename flag
    localHeader.writeUInt16LE(method, 8);
    localHeader.writeUInt16LE(dosTime, 10);
    localHeader.writeUInt16LE(dosDate, 12);
    localHeader.writeUInt32LE(checksum, 14);
    localHeader.writeUInt32LE(payload.length, 18);
    localHeader.writeUInt32LE(data.length, 22);
    localHeader.writeUInt16LE(nameBytes.length, 26);
    localHeader.writeUInt16LE(0, 28); // extra length

    localParts.push(localHeader, nameBytes, payload);

    // Central Directory Header (46 bytes + filename)
    const centralHeader = Buffer.alloc(46);
    centralHeader.writeUInt32LE(0x02014b50, 0);
    centralHeader.writeUInt16LE(0x0314, 4); // Unix, ZIP 2.0
    centralHeader.writeUInt16LE(20, 6); // version needed: 2.0
    centralHeader.writeUInt16LE(0x0800, 8); // UTF-8 filename flag
    centralHeader.writeUInt16LE(method, 10);
    centralHeader.writeUInt16LE(dosTime, 12);
    centralHeader.writeUInt16LE(dosDate, 14);
    centralHeader.writeUInt32LE(checksum, 16);
    centralHeader.writeUInt32LE(payload.length, 20);
    centralHeader.writeUInt32LE(data.length, 24);
    centralHeader.writeUInt16LE(nameBytes.length, 28);
    centralHeader.writeUInt16LE(0, 30); // extra length
    centralHeader.writeUInt16LE(0, 32); // comment length
    centralHeader.writeUInt16LE(0, 34); // disk start
    centralHeader.writeUInt16LE(0, 36); // internal attrs
    centralHeader.writeUInt32LE((0o100644 << 16) >>> 0, 38); // external attrs (-rw-r--r--)
    centralHeader.writeUInt32LE(offset, 42);

    centralParts.push(centralHeader, nameBytes);
    offset += localHeader.length + nameBytes.length + payload.length;
  }

  const centralDirectory = Buffer.concat(centralParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(sorted.length, 8);
  eocd.writeUInt16LE(sorted.length, 10);
  eocd.writeUInt32LE(centralDirectory.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);

  return Buffer.concat([...localParts, centralDirectory, eocd]);
}

/**
 * Read back a PKZIP archive's central directory and decompress every entry to
 * verify structural integrity, CRC32, and exact entry contents.
 */
export function readBackZipEntries(zipBuffer) {
  let eocdOffset = -1;
  for (
    let i = zipBuffer.length - 22;
    i >= Math.max(0, zipBuffer.length - 65557);
    i -= 1
  ) {
    if (zipBuffer.readUInt32LE(i) === 0x06054b50) {
      eocdOffset = i;
      break;
    }
  }
  if (eocdOffset < 0) {
    throw new Error(
      "Invalid ZIP archive: missing end-of-central-directory record",
    );
  }

  const totalEntries = zipBuffer.readUInt16LE(eocdOffset + 10);
  const cdOffset = zipBuffer.readUInt32LE(eocdOffset + 16);

  const out = new Map();
  let cursor = cdOffset;
  for (let i = 0; i < totalEntries; i += 1) {
    if (zipBuffer.readUInt32LE(cursor) !== 0x02014b50) {
      throw new Error(
        `Invalid central directory entry signature at offset ${cursor}`,
      );
    }
    const method = zipBuffer.readUInt16LE(cursor + 10);
    const expectedCrc = zipBuffer.readUInt32LE(cursor + 16);
    const compSize = zipBuffer.readUInt32LE(cursor + 20);
    const uncompSize = zipBuffer.readUInt32LE(cursor + 24);
    const nameLen = zipBuffer.readUInt16LE(cursor + 28);
    const extraLen = zipBuffer.readUInt16LE(cursor + 30);
    const commentLen = zipBuffer.readUInt16LE(cursor + 32);
    const localOffset = zipBuffer.readUInt32LE(cursor + 42);
    const name = zipBuffer
      .subarray(cursor + 46, cursor + 46 + nameLen)
      .toString("utf8");
    cursor += 46 + nameLen + extraLen + commentLen;

    if (zipBuffer.readUInt32LE(localOffset) !== 0x04034b50) {
      throw new Error(`Invalid local file header for ${name}`);
    }
    const localNameLen = zipBuffer.readUInt16LE(localOffset + 26);
    const localExtraLen = zipBuffer.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + localNameLen + localExtraLen;
    const compressed = zipBuffer.subarray(dataStart, dataStart + compSize);

    let data;
    if (method === 0) {
      data = Buffer.from(compressed);
    } else if (method === 8) {
      data = inflateRawSync(compressed);
    } else {
      throw new Error(
        `Unsupported ZIP compression method ${method} for ${name}`,
      );
    }
    if (data.length !== uncompSize) {
      throw new Error(`Size mismatch reading back ${name}`);
    }
    if (crc32(data) !== expectedCrc) {
      throw new Error(`CRC32 mismatch reading back ${name}`);
    }
    if (out.has(name)) {
      throw new Error(`Duplicate ZIP entry detected: ${name}`);
    }
    out.set(name, data);
  }
  return out;
}

// ─── Git Object Helpers ───────────────────────────────────────────────────────

function git(repoRoot, args, encoding = "utf8") {
  return execFileSync("git", args, {
    cwd: repoRoot,
    encoding,
    maxBuffer: 32 * 1024 * 1024,
  });
}

function resolveCommittedRevision(repoRoot, revision) {
  const sha = git(repoRoot, [
    "rev-parse",
    "--verify",
    `${revision}^{commit}`,
  ]).trim();
  if (!/^[0-9a-f]{40,64}$/.test(sha)) {
    throw new Error(`Revision '${revision}' did not resolve to a commit SHA`);
  }
  const timestampRaw = git(repoRoot, [
    "show",
    "-s",
    "--format=%ct",
    sha,
  ]).trim();
  const timestamp = Number.parseInt(timestampRaw, 10);
  if (!Number.isFinite(timestamp) || timestamp <= 0) {
    throw new Error(`Could not determine commit timestamp for ${sha}`);
  }
  return { sha, timestamp };
}

function readGitBlob(repoRoot, sha, gitPath) {
  return git(repoRoot, ["show", `${sha}:${gitPath}`], "buffer");
}

function listGitTreeFiles(repoRoot, sha, subdir) {
  const raw = git(repoRoot, [
    "ls-tree",
    "-r",
    "--name-only",
    sha,
    subdir,
  ]).trim();
  if (!raw) return [];
  return raw.split("\n").filter(Boolean).sort();
}

// ─── Validation Guards ────────────────────────────────────────────────────────

function parseStrictJsonManifest(label, buffer) {
  let parsed;
  try {
    parsed = JSON.parse(buffer.toString("utf8"));
  } catch (err) {
    throw new Error(`${label} is not valid strict JSON: ${err.message}`);
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(`${label} must be a JSON object`);
  }
  return parsed;
}

function requireSemver(label, value) {
  if (typeof value !== "string" || !SEMANTIC_VERSION.test(value)) {
    throw new Error(
      `${label} must declare a semantic version, got '${value ?? ""}'`,
    );
  }
  return value;
}

function verifySourceTreesMatchAllowlists(repoRoot, sha, target) {
  if (target === "antigravity" || target === "all") {
    const actual = listGitTreeFiles(repoRoot, sha, "plugins/myoxus");
    const expected = ANTIGRAVITY_ALLOWLIST.map(([, src]) => src).sort();
    if (JSON.stringify(actual) !== JSON.stringify(expected)) {
      throw new Error(
        `plugins/myoxus tree at ${sha} does not match the positive release allowlist.\nExpected: ${JSON.stringify(expected)}\nActual:   ${JSON.stringify(actual)}`,
      );
    }
  }
  if (target === "codex" || target === "all") {
    const actual = listGitTreeFiles(repoRoot, sha, "plugins/codex");
    const expected = CODEX_ALLOWLIST.map(([, src]) => src)
      .filter((src) => src.startsWith("plugins/codex/"))
      .sort();
    if (JSON.stringify(actual) !== JSON.stringify(expected)) {
      throw new Error(
        `plugins/codex tree at ${sha} does not match the positive release allowlist (no duplicated shared files or extras allowed).\nExpected: ${JSON.stringify(expected)}\nActual:   ${JSON.stringify(actual)}`,
      );
    }
  }
}

function validateAssembledEntries(targetName, entries) {
  const stagingDir = mkdtempSync(
    path.join(tmpdir(), `myoxus-plugin-stage-${targetName}-`),
  );
  try {
    for (const [archivePath, data] of entries) {
      if (targetName === "codex" && CODEX_FORBIDDEN_ENTRIES.has(archivePath)) {
        throw new Error(
          `Codex package contains forbidden file: ${archivePath}`,
        );
      }
      if (archivePath.endsWith(".json")) {
        parseStrictJsonManifest(`${targetName}:${archivePath}`, data);
      }
      const text = data.toString("utf8");
      for (const pattern of FORBIDDEN_CONTENT_PATTERNS) {
        if (pattern.regex.test(text)) {
          throw new Error(
            `${targetName}:${archivePath} matched forbidden content pattern '${pattern.name}'`,
          );
        }
      }
      const dest = path.join(stagingDir, archivePath);
      mkdirSync(path.dirname(dest), { recursive: true });
      writeFileSync(dest, data);
    }

    const secretFindings = scanForSecrets(stagingDir);
    if (secretFindings.length > 0) {
      throw new Error(
        `${targetName} secret scan failed:\n- ${secretFindings.join("\n- ")}`,
      );
    }
    const urlFindings = verifyPublicUrlOwnership(stagingDir);
    if (urlFindings.length > 0) {
      throw new Error(
        `${targetName} public URL ownership check failed:\n- ${urlFindings.join("\n- ")}`,
      );
    }
  } finally {
    rmSync(stagingDir, { recursive: true, force: true });
  }
}

function validateAntigravityManifest(manifest) {
  if (
    manifest.$schema !== "https://antigravity.google/schemas/v1/plugin.json"
  ) {
    throw new Error(
      "Antigravity plugin.json must declare https://antigravity.google/schemas/v1/plugin.json $schema",
    );
  }
  if (manifest.name !== "myoxus") {
    throw new Error(
      `Antigravity plugin.json name must be 'myoxus', got '${manifest.name}'`,
    );
  }
  if (manifest.displayName !== "Myoxus") {
    throw new Error("Antigravity plugin.json displayName must be 'Myoxus'");
  }
  if (manifest.extensions && Object.hasOwn(manifest.extensions, "com.openai")) {
    throw new Error(
      "Antigravity plugin.json must not contain extensions['com.openai']",
    );
  }
  if (manifest.license !== "AGPL-3.0-or-later") {
    throw new Error(
      `Antigravity plugin.json license must be AGPL-3.0-or-later`,
    );
  }
  if (manifest.logo !== "assets/logo.svg") {
    throw new Error("Antigravity plugin.json logo must be 'assets/logo.svg'");
  }
  if (
    !Array.isArray(manifest.suggestedPrompts) ||
    manifest.suggestedPrompts.length < 1
  ) {
    throw new Error(
      "Antigravity plugin.json must declare non-empty suggestedPrompts",
    );
  }
  return requireSemver("plugins/myoxus/plugin.json", manifest.version);
}

function validateAntigravityMcpConfig(config) {
  const mcpServer = config.mcpServers?.mcp;
  if (!mcpServer || typeof mcpServer !== "object") {
    throw new Error(
      "plugins/myoxus/mcp_config.json must declare mcpServers.mcp",
    );
  }
  if (mcpServer.url !== "https://${MYOXUS_HOST}/mcp") {
    throw new Error(
      `plugins/myoxus/mcp_config.json mcpServers.mcp.url must be 'https://\${MYOXUS_HOST}/mcp', got '${mcpServer.url ?? ""}'`,
    );
  }
  const hasHostVar =
    Array.isArray(mcpServer.variables) &&
    mcpServer.variables.some((v) => v && v.name === "MYOXUS_HOST");
  if (!hasHostVar) {
    throw new Error(
      "plugins/myoxus/mcp_config.json must declare the MYOXUS_HOST variable",
    );
  }
}

function validateCodexManifest(manifest) {
  if (
    manifest.$schema !==
    "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json"
  ) {
    throw new Error(
      "Codex plugin.json must declare Agent Plugins 1.0.0 $schema",
    );
  }
  if (manifest.name !== "myoxus") {
    throw new Error(
      `Codex plugin.json name must be 'myoxus', got '${manifest.name}'`,
    );
  }
  if (manifest.license !== "AGPL-3.0-or-later") {
    throw new Error("Codex plugin.json license must be AGPL-3.0-or-later");
  }
  const openai = manifest.extensions?.["com.openai"];
  if (!openai || typeof openai !== "object") {
    throw new Error("Codex plugin.json must declare extensions['com.openai']");
  }
  if (openai.requires_local_executor !== true) {
    throw new Error(
      "Codex plugin.json must set extensions['com.openai'].requires_local_executor = true",
    );
  }
  if (openai.onboardingSkill !== "./skills/setup/SKILL.md") {
    throw new Error(
      "Codex plugin.json must set extensions['com.openai'].onboardingSkill = './skills/setup/SKILL.md'",
    );
  }
  if (openai.apps !== undefined || openai.hooks !== undefined) {
    throw new Error("Codex plugin.json must not declare apps or hooks");
  }
  if (openai.interface?.displayName !== "Myoxus") {
    throw new Error("Codex plugin.json interface.displayName must be 'Myoxus'");
  }
  return requireSemver("plugins/codex/plugin.json", manifest.version);
}

function validateAntigravityZipWithCli(
  agyBin,
  zipPath,
  { allowMissingAgy = false, explicitAgyBin = false } = {},
) {
  try {
    execFileSync(agyBin, ["plugin", "validate", "--strict", zipPath], {
      stdio: ["ignore", "pipe", "pipe"],
      encoding: "utf8",
      timeout: 60_000,
    });
    return true;
  } catch (err) {
    if (allowMissingAgy && !explicitAgyBin && err?.code === "ENOENT") {
      return false;
    }
    throw err;
  }
}

// ─── Main Packaging API ───────────────────────────────────────────────────────

export function packageAgentPlugins({
  repoRoot = REPO_ROOT,
  revision,
  outputDir,
  target = "all",
  expectedVersion = "",
  agyBin = process.env.MYOXUS_AGY_BIN || "agy",
  allowMissingAgy = false,
  explicitAgyBin = Boolean(process.env.MYOXUS_AGY_BIN),
}) {
  if (!revision) {
    throw new Error("--revision <commit-or-tag> is required");
  }
  if (!outputDir) {
    throw new Error("--output-dir <dir> is required");
  }
  if (!VALID_TARGETS.has(target)) {
    throw new Error(
      `Unsupported --target '${target}'; expected antigravity, codex, or all`,
    );
  }
  if (expectedVersion) {
    requireSemver("--expected-version", expectedVersion);
  }

  const { sha, timestamp } = resolveCommittedRevision(repoRoot, revision);
  verifySourceTreesMatchAllowlists(repoRoot, sha, target);

  let antigravityVersion = null;
  let codexVersion = null;
  if (target === "antigravity" || target === "all") {
    const manifest = parseStrictJsonManifest(
      "plugins/myoxus/plugin.json",
      readGitBlob(repoRoot, sha, "plugins/myoxus/plugin.json"),
    );
    antigravityVersion = validateAntigravityManifest(manifest);
    const mcpConfig = parseStrictJsonManifest(
      "plugins/myoxus/mcp_config.json",
      readGitBlob(repoRoot, sha, "plugins/myoxus/mcp_config.json"),
    );
    validateAntigravityMcpConfig(mcpConfig);
  }
  if (target === "codex" || target === "all") {
    const manifest = parseStrictJsonManifest(
      "plugins/codex/plugin.json",
      readGitBlob(repoRoot, sha, "plugins/codex/plugin.json"),
    );
    codexVersion = validateCodexManifest(manifest);
  }
  if (target === "all" && antigravityVersion !== codexVersion) {
    throw new Error(
      `Plugin version mismatch across manifests: plugins/myoxus/plugin.json (${antigravityVersion}) != plugins/codex/plugin.json (${codexVersion})`,
    );
  }

  const version = antigravityVersion ?? codexVersion;
  if (expectedVersion && version !== expectedVersion) {
    throw new Error(
      `Plugin manifest version (${version}) does not match --expected-version (${expectedVersion})`,
    );
  }
  const resolvedOutDir = path.resolve(outputDir);
  mkdirSync(resolvedOutDir, { recursive: true });

  const targetsToBuild = target === "all" ? ["antigravity", "codex"] : [target];
  const artifacts = [];
  let agyCliValidated = null;

  for (const currentTarget of targetsToBuild) {
    const allowlist =
      currentTarget === "antigravity" ? ANTIGRAVITY_ALLOWLIST : CODEX_ALLOWLIST;
    const entries = allowlist.map(([archivePath, gitPath]) => [
      archivePath,
      readGitBlob(repoRoot, sha, gitPath),
    ]);

    validateAssembledEntries(currentTarget, entries);

    const zipBytes = buildDeterministicZip(entries, timestamp);
    const readback = readBackZipEntries(zipBytes);
    const expectedPaths = entries
      .map(([p]) => p)
      .sort((a, b) =>
        Buffer.compare(Buffer.from(a, "utf8"), Buffer.from(b, "utf8")),
      );
    const actualPaths = [...readback.keys()];
    if (JSON.stringify(actualPaths) !== JSON.stringify(expectedPaths)) {
      throw new Error(
        `ZIP readback entry list mismatch for ${currentTarget}: expected ${JSON.stringify(expectedPaths)}, got ${JSON.stringify(actualPaths)}`,
      );
    }
    for (const [archivePath, expectedBytes] of entries) {
      const actualBytes = readback.get(archivePath);
      if (!actualBytes || Buffer.compare(actualBytes, expectedBytes) !== 0) {
        throw new Error(
          `ZIP readback byte mismatch for ${currentTarget}:${archivePath}`,
        );
      }
    }

    const zipName = `myoxus-${currentTarget}-plugin-${version}.zip`;
    const zipPath = path.join(resolvedOutDir, zipName);
    const sha256Path = `${zipPath}.sha256`;
    const digest = createHash("sha256").update(zipBytes).digest("hex");

    writeFileSync(zipPath, zipBytes);
    writeFileSync(sha256Path, `${digest}  ${zipName}\n`, "utf8");

    if (currentTarget === "antigravity") {
      agyCliValidated = validateAntigravityZipWithCli(agyBin, zipPath, {
        allowMissingAgy,
        explicitAgyBin,
      });
    }

    artifacts.push({
      target: currentTarget,
      file: zipPath,
      filename: zipName,
      sha256File: sha256Path,
      sha256: digest,
      size: zipBytes.length,
      entries: actualPaths,
    });
  }

  return {
    schemaVersion: 1,
    producer: "build/scripts/release/package-agent-plugins.mjs",
    revision: sha,
    commitTimestamp: timestamp,
    version,
    ...(agyCliValidated !== null ? { agyCliValidated } : {}),
    artifacts,
  };
}

// ─── CLI Entry Point ──────────────────────────────────────────────────────────

function parseArgs(argv) {
  const opts = {
    revision: "",
    outputDir: "",
    target: "all",
    expectedVersion: "",
    agyBin: process.env.MYOXUS_AGY_BIN || "agy",
    allowMissingAgy: false,
    explicitAgyBin: Boolean(process.env.MYOXUS_AGY_BIN),
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--revision") {
      opts.revision = argv[++i] ?? "";
    } else if (arg === "--output-dir") {
      opts.outputDir = argv[++i] ?? "";
    } else if (arg === "--target") {
      opts.target = argv[++i] ?? "";
    } else if (arg === "--expected-version") {
      opts.expectedVersion = argv[++i] ?? "";
    } else if (arg === "--agy-bin") {
      opts.agyBin = argv[++i] ?? "";
      opts.explicitAgyBin = true;
    } else if (arg === "--allow-missing-agy") {
      opts.allowMissingAgy = true;
    } else if (arg === "-h" || arg === "--help") {
      console.log(
        "Usage: node build/scripts/release/package-agent-plugins.mjs --revision <commit-or-tag> --output-dir <dir> [--target antigravity|codex|all] [--expected-version <semver>] [--agy-bin <path>] [--allow-missing-agy]",
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return opts;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href
) {
  try {
    const opts = parseArgs(process.argv.slice(2));
    const result = packageAgentPlugins(opts);
    console.log(JSON.stringify(result, null, 2));
  } catch (err) {
    console.error(`[FAIL] package-agent-plugins: ${err.message}`);
    process.exit(1);
  }
}
