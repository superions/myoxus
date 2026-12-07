// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";

import {
  appendSearchOperator,
  documentExcerpt,
  extractSearchHighlightQuery,
} from "./index";

describe("Structured search operator helpers", () => {
  test("strips structured operators while keeping free-text highlight terms", () => {
    expect(
      extractSearchHighlightQuery(
        'tag:project/alpha folder:"Engineering/RFC" status:approved graph architecture',
      ),
    ).toBe("graph architecture");
  });

  test("falls back to alias values when query contains only alias operators", () => {
    expect(extractSearchHighlightQuery('alias:"PKM Core"')).toBe("PKM Core");
    expect(extractSearchHighlightQuery("tag:work status:draft")).toBe("");
  });

  test("appends operator prefixes without duplicating trailing operators", () => {
    expect(appendSearchOperator("", "tag:")).toBe("tag:");
    expect(appendSearchOperator("architecture", "folder:")).toBe(
      "architecture folder:",
    );
    expect(appendSearchOperator("architecture folder:", "folder:")).toBe(
      "architecture folder:",
    );
  });

  test("centers bounded excerpt around free-text match rather than operator tokens", () => {
    const body = `${"Intro context ".repeat(20)}Architecture overview for Myoxus graph.`;
    const excerpt = documentExcerpt(body, "tag:work Architecture");
    expect(excerpt).toContain("Architecture overview");
    expect(excerpt.length).toBeLessThanOrEqual(270);
  });
});
