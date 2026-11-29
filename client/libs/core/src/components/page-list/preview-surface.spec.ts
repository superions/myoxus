// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Store } from "@virgultum/editor/store";
import { describe, expect, test } from "vitest";

import { getPagePreviewText } from "./preview-surface";

function makeBlock(
  flavour: string,
  role: string,
  text?: string,
  children: any[] = [],
) {
  return {
    flavour,
    role,
    text: text !== undefined ? { toString: () => text } : undefined,
    children,
  };
}

describe("getPagePreviewText", () => {
  test("extracts content text while excluding edgeless surface blocks", () => {
    const store = {
      root: makeBlock("myoxus:page", "root", undefined, [
        makeBlock("myoxus:surface", "hub", "ignored surface"),
        makeBlock("myoxus:note", "hub", undefined, [
          makeBlock("myoxus:paragraph", "content", "First paragraph"),
          makeBlock("myoxus:image", "content"),
        ]),
      ]),
    } as unknown as Store;

    expect(getPagePreviewText(store)).toBe("First paragraph [image]");
  });

  test("returns empty string when root is absent", () => {
    expect(getPagePreviewText({ root: null } as unknown as Store)).toBe("");
  });
});
