import { describe, expect, test } from "vitest";

import {
  DIAGRAM_CATALOG,
  getDiagramCatalogEntries,
  getDiagramCatalogMaturity,
  MERMAID_CATALOG_TEMPLATE_PACK,
  recentDiagramDocs,
} from "./catalog";

describe("diagram catalog contracts", () => {
  test("exposes every semantic Mermaid type once plus first-class BPMN", () => {
    expect(
      DIAGRAM_CATALOG.filter(({ format }) => format === "bpmn"),
    ).toHaveLength(1);
    expect(new Set(DIAGRAM_CATALOG.map(({ id }) => id)).size).toBe(
      DIAGRAM_CATALOG.length,
    );
    expect(
      DIAGRAM_CATALOG.every(
        (entry) => entry.format !== "mermaid" || Boolean(entry.source.trim()),
      ),
    ).toBe(true);
    expect(getDiagramCatalogEntries("popular").length).toBeGreaterThan(0);
  });

  test("marks only the seven source-only catalog dialects", () => {
    const mermaidEntries = DIAGRAM_CATALOG.filter(
      ({ format }) => format === "mermaid",
    );
    expect(
      mermaidEntries.filter(({ sourceOnly }) => sourceOnly).map(({ id }) => id),
    ).toEqual([
      "swimlanes",
      "event-modeling",
      "tree-view",
      "wardley",
      "cynefin",
      "ishikawa",
      "venn",
    ]);
    expect(mermaidEntries.filter(({ sourceOnly }) => !sourceOnly)).toHaveLength(
      22,
    );
    expect(mermaidEntries.find(({ id }) => id === "kanban")?.sourceOnly).toBe(
      undefined,
    );
    expect(DIAGRAM_CATALOG.find(({ id }) => id === "bpmn")?.sourceOnly).toBe(
      undefined,
    );
  });

  test("marks BPMN and all 11 production Mermaid Diagram Studios as stable and keeps remaining catalog types in Alpha", () => {
    const stableIds = [
      "bpmn",
      "flowchart",
      "sequence",
      "state",
      "architecture",
      "c4",
      "class",
      "er",
      "requirement",
      "git-graph",
      "mindmap",
      "block",
    ] as const;
    const stableIdSet = new Set<string>(stableIds);
    expect(
      DIAGRAM_CATALOG.filter(
        ({ id }) => getDiagramCatalogMaturity(id) === "stable",
      ).map(({ id }) => id),
    ).toEqual([...stableIds]);
    expect(
      DIAGRAM_CATALOG.filter(
        ({ id }) => getDiagramCatalogMaturity(id) === "beta",
      ),
    ).toEqual([]);
    expect(
      DIAGRAM_CATALOG.every(
        ({ id }) =>
          stableIdSet.has(id) || getDiagramCatalogMaturity(id) === "alpha",
      ),
    ).toBe(true);
    const popularIds = new Set(
      getDiagramCatalogEntries("popular").map(({ id }) => id),
    );
    for (const id of stableIds) {
      expect(popularIds.has(id)).toBe(true);
      const entry = DIAGRAM_CATALOG.find((item) => item.id === id);
      if (id === "bpmn") {
        expect(entry?.format).toBe("bpmn");
      } else {
        expect(entry?.format).toBe("mermaid");
        if (entry?.format === "mermaid") {
          expect(entry.edgelessPlacement).toBe("native");
        }
      }
    }
  });

  test("starts flowchart-like visual Mermaid diagrams blank and keeps rich examples in the optional template pack", () => {
    const blankGraphIds = [
      "flowchart",
      "swimlanes",
      "sequence",
      "state",
      "event-modeling",
      "architecture",
      "c4",
      "class",
      "er",
      "requirement",
      "git-graph",
      "mindmap",
      "block",
    ] as const;
    for (const id of blankGraphIds) {
      const entry = DIAGRAM_CATALOG.find((item) => item.id === id);
      expect(entry?.format).toBe("mermaid");
      if (entry?.format !== "mermaid") continue;
      expect(entry.source).not.toContain("-->");
      expect(entry.source).not.toContain("participant ");
      expect(entry.source).not.toContain("Start");
    }
    expect(
      MERMAID_CATALOG_TEMPLATE_PACK.some(
        (entry) =>
          entry.id === "flowchart-approval" && entry.source.includes("-->"),
      ),
    ).toBe(true);
    expect(
      MERMAID_CATALOG_TEMPLATE_PACK.some(
        (entry) =>
          entry.id === "sequence-basic" &&
          entry.source.includes("participant User"),
      ),
    ).toBe(true);
  });

  test("returns at most ten diagrams in descending activity order", () => {
    const docs = Array.from({ length: 12 }, (_, index) => ({
      id: `diagram-${index}`,
      meta$: { value: { updatedDate: index } },
    }));

    expect(recentDiagramDocs(docs).map(({ id }) => id)).toEqual([
      "diagram-11",
      "diagram-10",
      "diagram-9",
      "diagram-8",
      "diagram-7",
      "diagram-6",
      "diagram-5",
      "diagram-4",
      "diagram-3",
      "diagram-2",
    ]);
  });
});
