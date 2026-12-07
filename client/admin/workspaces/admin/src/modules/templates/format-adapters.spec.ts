import { TemplateSourceType, TemplateStatusType } from "@myoxus/graphql";
import { describe, expect, test } from "vitest";

import {
  adaptCatalogEntry,
  cssAspectRatioForPresentation,
  isPresentationCatalogEntry,
} from "./format-adapters";

// adaptCatalogEntry

describe("adaptCatalogEntry", () => {
  const raw = {
    id: "tpl-1",
    slug: "weekly-standup",
    title: "Weekly Standup",
    description: "A weekly meeting template",
    category: "work",
    tags: ["team", "sync"],
    kind: "page",
    status: TemplateStatusType.Active,
    source: TemplateSourceType.Bundle,
    minClientVersion: 0,
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-02-01T00:00:00Z",
    archivedAt: null,
  };

  test("falls back to TemplateSourceType.Bundle when source is missing", () => {
    const withoutSource = {
      ...raw,
      source: undefined as unknown as TemplateSourceType,
    };
    const vm = adaptCatalogEntry(withoutSource);
    expect(vm.source).toBe(TemplateSourceType.Bundle);
    expect(vm.kind).toBe("page");
  });

  test("classifies presentations strictly from authoritative kind", () => {
    expect(isPresentationCatalogEntry({ kind: "presentation" })).toBe(true);
    expect(isPresentationCatalogEntry({ kind: "page" })).toBe(false);
    expect(isPresentationCatalogEntry({ kind: null })).toBe(false);
  });

  test("converts presentation aspectRatio labels to CSS aspect-ratio values with slideSize fallback", () => {
    expect(cssAspectRatioForPresentation("4:3")).toBe("4 / 3");
    expect(cssAspectRatioForPresentation("16:10")).toBe("16 / 10");
    expect(
      cssAspectRatioForPresentation("custom", { width: 1200, height: 900 }),
    ).toBe("1200 / 900");
    expect(cssAspectRatioForPresentation(null)).toBe("16 / 9");
  });
});

// adaptAssignment

// adaptRevision

// adaptJob

// adaptDefaultPolicy
