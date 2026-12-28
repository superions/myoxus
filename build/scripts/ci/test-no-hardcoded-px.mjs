// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const scanner = fileURLToPath(
  new URL("./verify-frontend-no-hardcoded-px.mjs", import.meta.url),
);

function runScanner(files, extraArgs = ["--check", "--max-findings=0"]) {
  const root = mkdtempSync(path.join(tmpdir(), "myoxus-no-px-guard-"));
  try {
    for (const [file, source] of files) {
      const target = path.join(root, file);
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, source);
    }
    const result = spawnSync(process.execPath, [scanner, ...extraArgs], {
      cwd: root,
      encoding: "utf8",
      timeout: 10000,
    });
    assert.ifError(result.error);
    return { status: result.status, output: result.stdout + result.stderr };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("detects all four disallowed hardcoded-px rules with true positives", () => {
  const files = new Map([
    [
      "client/libs/ui-facade/src/sample.css",
      [
        ".panel { width: 320px; height: 2.5px; margin-top: -6px; }",
        ".hairline { border: 1px solid currentColor; outline-width: 2px; gap: 0px; }",
      ].join("\n"),
    ],
    [
      "client/libs/core/src/sample-chrome.tsx",
      [
        "import type { CSSProperties } from 'react';",
        "const BOX_STYLE: CSSProperties = { minWidth: 240, marginInlineStart: 16 };",
        "const AS_STYLE = { paddingBlockEnd: 12, content: '{' } as CSSProperties;",
        "export const Arrow = ({ sep = '{', width = 300 }: { sep?: string; width?: number }) => {",
        "  const re = /`## ([^`]+)`/;",
        '  const tpl = `${sep ? "{" : ""}` + "20Px";',
        "  return (",
        '    <Stack label="a > b :)" w={320} gap={4} py={6} leftSectionWidth={26} mah="448px" style={{ bg: `${sep ? `foo}` : "bar"}`, width: 28, height: 22 }}>',
        "      <Foo<Bar> w={280} />",
        "      <Select comboboxProps={{ withinPortal: false, width: 220, offset: 6 }} />",
        '      <Tooltip options={{ style: { maxWidth: 320, whiteSpace: "normal" } }}>',
        "        <Box styles={{ root: { paddingInline: 12 } }} />",
        "      </Tooltip>",
        "    </Stack>",
        "  );",
        "};",
        "export function Demo(ctx: unknown, { width = 368 }: { width?: number }) {",
        "  return <Box>{String(ctx)}{width}</Box>;",
        "}",
      ].join("\n"),
    ],
    [
      "client/libs/ui-facade/src/data-views/charts/scatter-point-editor.tsx",
      "export const Editor = () => <Table.ScrollContainer minWidth={500} />;",
    ],
    [
      "client/admin/workspaces/admin/src/modules/branding/admin-panel.tsx",
      "export const Branding = () => <Stack w={360} />;",
    ],
  ]);

  const result = runScanner(files, ["--report", "--check", "--max-findings=0"]);
  assert.equal(result.status, 1, result.output);
  assert.match(
    result.output,
    /css-hardcoded-px\tclient\/libs\/ui-facade\/src\/sample\.css:1\t320px/,
  );
  assert.match(
    result.output,
    /css-hardcoded-px\tclient\/libs\/ui-facade\/src\/sample\.css:1\t2\.5px/,
  );
  assert.match(
    result.output,
    /css-hardcoded-px\tclient\/libs\/ui-facade\/src\/sample\.css:1\t-6px/,
  );
  assert.match(
    result.output,
    /css-hardcoded-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:6\t20Px/,
  );
  assert.match(
    result.output,
    /css-hardcoded-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:8\t448px/,
  );
  assert.match(
    result.output,
    /jsx-numeric-layout-prop\tclient\/libs\/core\/src\/sample-chrome\.tsx:8\tw=\{320\}/,
  );
  assert.match(
    result.output,
    /jsx-numeric-layout-prop\tclient\/libs\/core\/src\/sample-chrome\.tsx:8\tgap=\{4\}/,
  );
  assert.match(
    result.output,
    /jsx-numeric-layout-prop\tclient\/libs\/core\/src\/sample-chrome\.tsx:8\tpy=\{6\}/,
  );
  assert.match(
    result.output,
    /jsx-numeric-layout-prop\tclient\/libs\/core\/src\/sample-chrome\.tsx:8\tleftSectionWidth=\{26\}/,
  );
  assert.match(
    result.output,
    /jsx-numeric-layout-prop\tclient\/libs\/core\/src\/sample-chrome\.tsx:9\tw=\{280\}/,
  );
  assert.match(
    result.output,
    /style-numeric-layout-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:2\tminWidth: 240/,
  );
  assert.match(
    result.output,
    /style-numeric-layout-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:2\tmarginInlineStart: 16/,
  );
  assert.match(
    result.output,
    /style-numeric-layout-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:3\tpaddingBlockEnd: 12/,
  );
  assert.match(
    result.output,
    /style-numeric-layout-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:8\twidth: 28/,
  );
  assert.match(
    result.output,
    /style-numeric-layout-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:8\theight: 22/,
  );
  assert.match(
    result.output,
    /style-numeric-layout-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:10\twidth: 220/,
  );
  assert.match(
    result.output,
    /style-numeric-layout-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:11\tmaxWidth: 320/,
  );
  assert.match(
    result.output,
    /style-numeric-layout-px\tclient\/libs\/core\/src\/sample-chrome\.tsx:12\tpaddingInline: 12/,
  );
  assert.match(
    result.output,
    /default-numeric-ui-width\tclient\/libs\/core\/src\/sample-chrome\.tsx:4\twidth = 300/,
  );
  assert.match(
    result.output,
    /default-numeric-ui-width\tclient\/libs\/core\/src\/sample-chrome\.tsx:17\twidth = 368/,
  );
  // scatter-point-editor.tsx and admin/modules/branding/* are UI chrome, NOT allowlisted.
  assert.match(
    result.output,
    /jsx-numeric-layout-prop\tclient\/libs\/ui-facade\/src\/data-views\/charts\/scatter-point-editor\.tsx:1\tminWidth=\{500\}/,
  );
  assert.match(
    result.output,
    /jsx-numeric-layout-prop\tclient\/admin\/workspaces\/admin\/src\/modules\/branding\/admin-panel\.tsx:1\tw=\{360\}/,
  );
  // Hairlines in sample.css line 2 must not be flagged.
  assert.doesNotMatch(result.output, /sample\.css:2/);
});

test("preserves exact line numbers after astral Unicode comments", () => {
  const files = new Map([
    [
      "client/web/workspaces/web/src/unicode.tsx",
      `// ${"🎨".repeat(25)}\nconst ok = 1;\nconst bad = "320px";\n`,
    ],
  ]);
  const result = runScanner(files, ["--report", "--check", "--max-findings=0"]);
  assert.equal(result.status, 1, result.output);
  assert.match(
    result.output,
    /css-hardcoded-px\tclient\/web\/workspaces\/web\/src\/unicode\.tsx:3\t320px\tconst bad = "320px";/,
  );
});

test("zero false positives on hairlines, comments, Floating UI, domain objects, charts, strings, and allowlisted files", () => {
  const files = new Map([
    [
      "client/libs/ui-facade/src/clean.css",
      [
        "/* 320px inside block comment is ignored */",
        ".ok { border: 1px solid red; outline: 2px solid blue; top: 0px; transform: translateX(0.5px); }",
        ".scaled { border-width: calc(var(--mantine-scale) * 1px); width: 20rem; }",
      ].join("\n"),
    ],
    [
      "client/libs/ui-facade/src/floating-and-comments.tsx",
      [
        "// 200px inside line comment",
        "/* 400px inside block comment */",
        "const menuFloatingMiddlewares = { flip: { padding: 8 }, shift: { crossAxis: true, padding: 8 }, size: { padding: 5 } };",
        "const domainObj = { width: 8, padding: 3, uniqueId: { prefix: '', startNumber: 1, padding: 3 } };",
        'const url = "https://example.com/path";',
        'const tokenName = "icon-24px --spacing-16px";',
        'const codeExample = "<Box w={320} style={{ width: 320 }} /> ({ width = 300 })";',
        'const PREFETCH_ROOT_MARGIN = "320px 0px";',
        'const observerOpts = { rootMargin: "200px 0px" };',
        'const options = [{ value: "small", label: "8px" }, { value: "large", label: "32px" }];',
        "export function Clean() {",
        "  const width = 300;",
        "  const obj = { width: 0 };",
        "  obj.width = 300;",
        "  const mw = { padding: 8 };",
        "  const safeAs = { content: '}' } as React.CSSProperties;",
        "  const assignInObj = ({ a: (obj.width = 320) });",
        "  void [width, mw, safeAs, assignInObj];",
        "  return (",
        "    <>",
        "      {/* Native default clips persistent results at 200px. */}",
        '      <Stack gap="sm" w="20rem" p={0} m={1} gap={2}>',
        '        <Select comboboxProps={{ middlewares: { flip: { padding: 8 } }, width: "12rem" }} />',
        "        <AreaChart yAxisProps={{ width: 72 }} areaChartProps={{ margin: { top: 10, right: 6, bottom: 6, left: 6 } }} />",
        "        <Background variant='dots' gap={24} />",
        "      </Stack>",
        "    </>",
        "  );",
        "}",
        "const marker = { type: MarkerType.ArrowClosed, width: 16, height: 16 };",
      ].join("\n"),
    ],
    // Explicitly allowlisted technical exception files
    [
      "client/libs/ui-facade/src/data-views/charts/charts.css",
      ".chart { width: 400px; height: 240px; }",
    ],
    [
      "client/libs/ui-facade/src/data-views/charts/sankey-chart.tsx",
      "export const S = () => <Box w={500} />;",
    ],
    [
      "client/libs/ui-facade/src/shell/app-tab-strip.tsx",
      'const style = { paddingLeft: "var(--myoxus-traffic-light-reserve, 70px)" };',
    ],
    [
      "client/libs/core/src/mobile/sheet.tsx",
      "export const Mobile = () => <Box w={360} />;",
    ],
    [
      "client/libs/core/src/example.spec.tsx",
      "export const Spec = () => <Box w={360} />;",
    ],
  ]);

  const result = runScanner(files, ["--report", "--check", "--max-findings=0"]);
  assert.equal(result.status, 0, result.output);
  assert.match(result.output, /findings=0/);
});

test("monotonic --max-findings threshold validates inputs and enforces ceiling", () => {
  const files = new Map([
    [
      "client/web/workspaces/web/src/demo.tsx",
      "export const Demo = () => <Box w={320} h={160} />;",
    ],
  ]);

  const passAtTwo = runScanner(files, ["--check", "--max-findings=2"]);
  assert.equal(passAtTwo.status, 0, passAtTwo.output);

  const failAtOne = runScanner(files, ["--check", "--max-findings=1"]);
  assert.equal(failAtOne.status, 1, failAtOne.output);
  assert.match(failAtOne.output, /2 findings exceeds MAX_FINDINGS=1/);

  const emptyFlag = runScanner(files, ["--check", "--max-findings="]);
  assert.equal(emptyFlag.status, 2, emptyFlag.output);

  const floatFlag = runScanner(files, ["--check", "--max-findings=1.5"]);
  assert.equal(floatFlag.status, 2, floatFlag.output);
});
