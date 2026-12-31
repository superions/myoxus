// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { buildSchema, Kind, parse, visit } from "graphql";
import { describe, expect, it } from "vitest";

import * as operationsEmitter from "../../operations-emitter.mjs";

const REPO_ROOT = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "../../../../..",
);
const GQL_ROOT = resolve(REPO_ROOT, "client/libs/graphql/src/graphql");
const SKIPPED_DIRS = new Set(["node_modules", ".tsbuild", "dist", ".git"]);

const capitalize = (text: string) =>
  text ? text[0].toUpperCase() + text.slice(1) : "";
const uncapitalize = (text: string) =>
  text ? text[0].toLowerCase() + text.slice(1) : "";

function runtimeExportId(name: string, operation: string): string {
  const base = uncapitalize(name);
  const suffix = capitalize(operation);
  return base.endsWith(suffix) ? base : `${base}${suffix}`;
}

function collectFiles(
  dir: string,
  predicate: (fullPath: string) => boolean,
): string[] {
  const results: string[] = [];
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return results;
  }
  for (const entry of entries) {
    if (SKIPPED_DIRS.has(entry.name)) continue;
    const fullPath = join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...collectFiles(fullPath, predicate));
    } else if (entry.isFile() && predicate(fullPath)) {
      results.push(fullPath);
    }
  }
  return results;
}

describe("GraphQL codegen hygiene guards", () => {
  it("keeps zero dead .gql operations and zero unreferenced .gql fragments", () => {
    const gqlFiles = collectFiles(GQL_ROOT, (file) => file.endsWith(".gql"));
    const operations: Array<{
      file: string;
      opName: string;
      exportName: string;
      operation: string;
      node: ReturnType<typeof parse>["definitions"][number];
    }> = [];
    const fragments = new Map<
      string,
      { file: string; node: ReturnType<typeof parse>["definitions"][number] }
    >();

    for (const file of gqlFiles) {
      const rel = relative(GQL_ROOT, file);
      const doc = parse(readFileSync(file, "utf8"));
      for (const definition of doc.definitions) {
        if (definition.kind === Kind.OPERATION_DEFINITION && definition.name) {
          operations.push({
            file: rel,
            opName: definition.name.value,
            exportName: runtimeExportId(
              definition.name.value,
              definition.operation,
            ),
            operation: definition.operation,
            node: definition,
          });
        } else if (definition.kind === Kind.FRAGMENT_DEFINITION) {
          fragments.set(definition.name.value, { file: rel, node: definition });
        }
      }
    }

    // Check fragment reachability from at least one operation.
    const reachableFragments = new Set<string>();
    const markFragment = (name: string) => {
      if (reachableFragments.has(name)) return;
      reachableFragments.add(name);
      const entry = fragments.get(name);
      if (!entry) return;
      visit(entry.node, {
        [Kind.FRAGMENT_SPREAD](spread) {
          markFragment(spread.name.value);
        },
      });
    };
    for (const op of operations) {
      visit(op.node, {
        [Kind.FRAGMENT_SPREAD](spread) {
          markFragment(spread.name.value);
        },
      });
    }
    const unreferencedFragments = [...fragments.entries()]
      .filter(([name]) => !reachableFragments.has(name))
      .map(([name, info]) => `${info.file}::${name}`);
    expect(
      unreferencedFragments,
      `Unreferenced .gql fragments found: ${unreferencedFragments.join(", ")}`,
    ).toEqual([]);

    // Scan production TS/TSX under client/ (excluding generated graphql files and tests).
    const graphqlSrcPrefix = `${resolve(REPO_ROOT, "client/libs/graphql/src")}/`;
    const prodTsFiles = collectFiles(
      resolve(REPO_ROOT, "client"),
      (file) =>
        /\.(ts|tsx|mts|cts)$/.test(file) &&
        !file.startsWith(graphqlSrcPrefix) &&
        !file.includes("/__tests__/") &&
        !/\.(spec|test|bench)\./.test(file),
    );
    const prodTsSource = prodTsFiles
      .map((file) => readFileSync(file, "utf8"))
      .join("\n");

    // Scan native iOS Swift and Android Kotlin consumers under client/apps/{ios,android}/.
    const nativeFiles = [
      ...collectFiles(resolve(REPO_ROOT, "client/apps/ios"), (file) =>
        file.endsWith(".swift"),
      ),
      ...collectFiles(
        resolve(REPO_ROOT, "client/apps/android"),
        (file) => file.endsWith(".kt") || file.endsWith(".kts"),
      ),
    ];
    const nativeSource = nativeFiles
      .map((file) => readFileSync(file, "utf8"))
      .join("\n");

    // Frozen Sync-Barrier #2 (`WD-04b`) operations awaiting Wave 2 Lane B
    // consumption (`WD-05a-1`, `WD-05b-1b`, `WD-06b`). Remove each entry once
    // its production client consumer lands.
    const stagedBarrierOperations = new Set([
      "operations/word-docs.gql::wordDocInfo",
      "operations/word-docs.gql::createWordDoc",
      "operations/word-docs.gql::renameWordDoc",
      "operations/word-docs.gql::duplicateWordDoc",
      "operations/word-docs.gql::instantiateWordDocTemplate",
      "operations/word-docs.gql::unlockWordDocProtection",
    ]);

    const deadOperations: string[] = [];
    for (const op of operations) {
      if (stagedBarrierOperations.has(`${op.file}::${op.opName}`)) {
        continue;
      }
      const tsPattern = new RegExp(`\\b${op.exportName}\\b`);
      const nativeClassName = `${capitalize(op.opName)}${capitalize(op.operation)}`;
      const nativePattern = new RegExp(`\\b${nativeClassName}\\b`);
      if (!tsPattern.test(prodTsSource) && !nativePattern.test(nativeSource)) {
        deadOperations.push(`${op.file}::${op.opName} (${op.exportName})`);
      }
    }
    expect(
      deadOperations,
      `Dead .gql operations with zero production or native consumers:\n${deadOperations.join("\n")}`,
    ).toEqual([]);
  });

  it("omits monolithic Queries/Mutations unions and composes fragments via internal constants", () => {
    const operationsSource = readFileSync(
      resolve(REPO_ROOT, "client/libs/graphql/src/operations.ts"),
      "utf8",
    );
    expect(operationsSource).not.toMatch(/^export type Queries =/m);
    expect(operationsSource).not.toMatch(/^export type Mutations =/m);

    const indexSource = readFileSync(
      resolve(REPO_ROOT, "client/libs/graphql/src/graphql/index.ts"),
      "utf8",
    );
    expect(indexSource).toMatch(/^const _f_[A-Za-z0-9_]+ = `/m);
    expect(indexSource).toContain("${_f_");
    expect(indexSource).not.toMatch(/^export const [a-zA-Z0-9_]+Fragment\b/m);
    // Fragment definitions must only appear inside their single `_f_<Name>` owner,
    // never pasted verbatim inside exported operation template strings.
    const fragmentHeaderMatches = [
      ...indexSource.matchAll(/fragment ([A-Za-z0-9_]+) on /g),
    ];
    const counts = new Map<string, number>();
    for (const match of fragmentHeaderMatches) {
      const name = match[1];
      counts.set(name, (counts.get(name) ?? 0) + 1);
    }
    const duplicated = [...counts.entries()]
      .filter(([, count]) => count > 1)
      .map(([name, count]) => `${name} (${count}x)`);
    expect(
      duplicated,
      `Duplicated fragment bodies found in graphql/index.ts: ${duplicated.join(", ")}`,
    ).toEqual([]);
  });

  it("fails codegen when an unreferenced fragment is present", () => {
    const root = mkdtempSync(join(tmpdir(), "myoxus-gql-unused-frag-"));
    const output = join(root, "index.ts");
    const schema = buildSchema("type Query { value: String! }");
    const rawSDL =
      "query activeOp { value } fragment UnusedFragment on Query { value }";
    try {
      expect(() =>
        operationsEmitter.plugin(
          schema,
          [{ location: "unused.gql", rawSDL, document: parse(rawSDL) }],
          { output },
        ),
      ).toThrow(/Unreferenced GraphQL fragment\(s\) found: UnusedFragment/);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
