import { describe, expect, test } from "vitest";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { mkdtemp, mkdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

import { generateI18nSource } from "./generate";
import { findTranslationSources } from "./source-files";

const REPO_ROOT = resolve(import.meta.dirname, "../../..");

test("cleanup scans only live client/editor sources and retains linked source files", async () => {
  const root = await mkdtemp(join(tmpdir(), "myoxus-i18n-sources-"));
  const included = [
    "client/web/top.ts",
    "client/web/deep/view.tsx",
    "client/web/component.jsx",
    "virgultum/editor/code.js",
  ];
  const excluded = [
    "client/web/.hidden.ts",
    "client/web/readme.md",
    "client/web/dist/generated.ts",
    "client/web/lib/generated.ts",
    "client/web/node_modules/pkg/index.ts",
    "virgultum/node_modules/pkg/index.ts",
    "client/libs/i18n/src/resources/en.ts",
    "client/libs/i18n/src/i18n.gen.ts",
    "server/tool.ts",
  ];
  try {
    for (const path of [...included, ...excluded]) {
      const absolute = join(root, path);
      await mkdir(dirname(absolute), { recursive: true });
      await writeFile(absolute, "// source");
    }
    await symlink(join(root, included[0]), join(root, "client/web/linked.ts"));
    expect((await findTranslationSources(root)).sort()).toEqual(
      [...included, "client/web/linked.ts"]
        .map((path) => join(root, path))
        .sort(),
    );
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

describe("generateI18nSource", () => {
  test("emits plain, interpolated, plural and component contracts", () => {
    const source = generateI18nSource({
      plain: "Plain text",
      greeting: "Hello {{name}}",
      selected: "{{count}} selected",
      selected_one: "{{count}} item selected",
      selected_other: "{{count}} items selected",
      rich: "Open <1>{{name}}</1>",
      less: "<",
    });

    expect(source).toContain('["plain"](): string;');
    expect(source).toContain('readonly ["name"]: string;');
    expect(source).toContain('readonly ["count"]: string | number | bigint;');
    expect(source).toContain(
      '["rich"]: ComponentType<\n    TypedTransProps<\n      {',
    );
    expect(source).toContain('readonly ["1"]: JSX.Element;');
    expect(source).toContain('readonly ["dummyI18nTag"]: JSX.Element;');
  });

  test("is deterministic for the resource insertion order", () => {
    const resources = { first: "First", second: "Second" };

    expect(generateI18nSource(resources)).toBe(generateI18nSource(resources));
  });
});

describe("static i18n key safety contracts", () => {
  test("I18nInstance never exposes an open [unknownKey: string] index signature", () => {
    const i18nextSource = readFileSync(
      join(REPO_ROOT, "client/libs/i18n/src/i18next.ts"),
      "utf8",
    );
    expect(i18nextSource).not.toMatch(/\[\s*unknownKey\s*:\s*string\s*\]/);
    expect(i18nextSource).toContain(
      "as typeof I18nMethod & MyoxusI18nFunctions;",
    );
  });

  test("all static i18nKey attributes and bracket/t.t literal lookups in client/ exist in en.json", () => {
    const en = JSON.parse(
      readFileSync(
        join(REPO_ROOT, "client/libs/i18n/src/resources/en.json"),
        "utf8",
      ),
    ) as Record<string, string>;
    const enKeys = new Set(Object.keys(en));
    const hasKey = (key: string) =>
      enKeys.has(key) || enKeys.has(`${key}_one`) || enKeys.has(`${key}_other`);

    const files = execFileSync(
      "git",
      [
        "ls-files",
        "-z",
        "--",
        "client/libs/core/src",
        "client/libs/ui-facade/src",
        "client/web/src",
        "client/admin/src",
        "client/apps",
      ],
      { cwd: REPO_ROOT, encoding: "utf8" },
    )
      .split("\0")
      .filter(
        (file) =>
          /\.[cm]?[jt]sx?$/.test(file) && !/\.(?:spec|test)\./.test(file),
      );

    const missing: string[] = [];
    const patterns: ReadonlyArray<[string, RegExp]> = [
      [
        "bracket",
        /\b(?:t|i18n|I18n|translations|copy)\s*\[\s*(["'])([^"'\\]+)\1\s*\]/g,
      ],
      // Static t.t("key") without an explicit string default fallback argument.
      [
        "t.t",
        /\b(?:t|i18n|I18n|translations|copy)\.t\s*\(\s*(["'])([^"'\\]+)\1\s*\)/g,
      ],
      ["i18nKey", /\bi18nKey\s*(?:=|:)\s*(["'])([^"'\\]+)\1/g],
    ];

    for (const file of files) {
      const source = readFileSync(join(REPO_ROOT, file), "utf8");
      for (const [kind, regex] of patterns) {
        regex.lastIndex = 0;
        let match: RegExpExecArray | null;
        while ((match = regex.exec(source))) {
          const key = match[2];
          if (!hasKey(key)) {
            const line = source.slice(0, match.index).split("\n").length;
            missing.push(`${file}:${line} [${kind}] -> ${key}`);
          }
        }
      }
    }

    expect(missing).toEqual([]);
  });
});
