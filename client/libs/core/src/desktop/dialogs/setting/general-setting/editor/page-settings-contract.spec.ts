// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { readFileSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, test } from "vitest";

const schemaRoot = join(
  process.cwd(),
  "client/libs/core/src/desktop/dialogs/setting/schema-ui",
);
const editorSettingsPath = join(schemaRoot, "editor-settings.tsx");
const schemaRendererPath = join(schemaRoot, "schema-renderer.tsx");
const edgelessPreviewPath = join(
  process.cwd(),
  "client/libs/core/src/desktop/dialogs/setting/general-setting/editor/edgeless/preview.tsx",
);

const EDGELESS_TOOL_TEST_IDS = [
  "editor-settings-section-edgeless-note",
  "editor-settings-section-edgeless-text",
  "editor-settings-section-edgeless-shape",
  "editor-settings-section-edgeless-frame",
  "editor-settings-section-edgeless-connector",
  "editor-settings-section-edgeless-pen",
  "editor-settings-section-edgeless-mind-map",
];

describe("editor page settings structure", () => {
  test("full-width editing is a facade settings section, not a small row heading", () => {
    const source = readFileSync(editorSettingsPath, "utf8");

    expect(source).toMatch(
      /<SettingsSection[\s\S]*com\.myoxus\.settings\.editorSettings\.page\.full-width\.title/,
    );
    expect(source).toMatch(
      /<SettingsSection[\s\S]*com\.myoxus\.settings\.editorSettings\.page\.full-width\.description/,
    );
    expect(source).toContain('testId="editor-settings-section-page"');
    expect(source).not.toContain(
      '<SettingWrapper title={t["com.myoxus.settings.editorSettings.page"]()}>',
    );
  });

  test("edgeless settings use real settings sections for every tool group", () => {
    const source = readFileSync(editorSettingsPath, "utf8");
    const renderer = readFileSync(schemaRendererPath, "utf8");

    expect(source).toContain('testId: "editor-settings-section-general"');
    expect(source).toContain(
      'testId: "editor-settings-section-edgeless-general"',
    );
    expect(renderer).toContain("<SettingsSection");
    for (const testId of EDGELESS_TOOL_TEST_IDS) {
      expect(source, testId).toContain(`testId: "${testId}"`);
    }
    expect(source).toContain("<EdgelessStylePreview");
  });

  test("edgeless style previews stay lightweight without live editor hosts or raw chrome", () => {
    const source = readFileSync(edgelessPreviewPath, "utf8");

    expect(source).toContain("EditorPreviewFrame");
    expect(source).toContain("ColorDot");
    expect(source).toContain("Badge");
    expect(source).not.toContain("BlockStdScope");
    expect(source).not.toContain("EditorHost");
    expect(source).not.toContain("GfxController");
    expect(source).not.toContain("<svg");
  });

  test("edgeless settings localize visible palette labels without exposing raw keys", () => {
    const renderer = readFileSync(schemaRendererPath, "utf8");
    const editorSource = readFileSync(editorSettingsPath, "utf8");

    expect(renderer).toContain("translatePaletteLabel");
    expect(renderer).toContain(
      "com.myoxus.settings.editorSettings.edgeless.palette.",
    );
    expect(editorSource).not.toMatch(
      /(?:currentColor|fillColor|strokeColor|textColor)\.key/,
    );
    expect(renderer).not.toMatch(/>\s*\{key\}\s*<\/MenuItem>/);
  });

  test("edgeless text uses myoxus:edgeless-text schema, server-projected fonts, and disallows StrokeStyle.None on connectors", () => {
    const editorSource = readFileSync(editorSettingsPath, "utf8");

    expect(editorSource).toContain('settings["myoxus:edgeless-text"]');
    expect(editorSource).toContain('patch("myoxus:edgeless-text"');
    expect(editorSource).not.toContain("settings.text");
    expect(editorSource).toContain("TextUtils.getFontFamilies()");
    expect(editorSource).toContain("<EditorReadingSizeSelect />");
    expect(editorSource).toContain("SpellCheckSettings");
    expect(editorSource).toContain("connectorStrokeStyleOptions");
  });
});
