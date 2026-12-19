import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, test } from "vitest";

import {
  DIAGRAM_CATALOG,
  getDiagramCatalogEntries,
  getDiagramCatalogMaturity,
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

  test("marks BPMN, all 11 GFX Mermaid Diagram Studios, all 5 structured studios and all 6 interactive chart studios as stable and keeps remaining 7 Source only dialects in Alpha", () => {
    const stableIds = [
      "bpmn",
      "flowchart",
      "sequence",
      "state",
      "journey",
      "architecture",
      "c4",
      "class",
      "er",
      "requirement",
      "git-graph",
      "packet",
      "gantt",
      "timeline",
      "kanban",
      "mindmap",
      "block",
      "pie",
      "quadrant",
      "radar",
      "sankey",
      "xy-chart",
      "treemap",
    ] as const;
    const gfxStudioIds = new Set<string>([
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
    ]);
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
    // Every Popular catalog entry is production-ready (zero Alpha badges).
    for (const entry of getDiagramCatalogEntries("popular")) {
      expect(getDiagramCatalogMaturity(entry.id)).toBe("stable");
    }
    for (const id of stableIds) {
      const entry = DIAGRAM_CATALOG.find((item) => item.id === id);
      if (id === "bpmn") {
        expect(entry?.format).toBe("bpmn");
      } else {
        expect(entry?.format).toBe("mermaid");
        if (entry?.format === "mermaid" && gfxStudioIds.has(id)) {
          expect(entry.edgelessPlacement).toBe("native");
        }
      }
    }
  });

  test("starts production visual Mermaid diagrams blank and keeps rich examples in the optional template pack", () => {
    const blankMermaidIds = [
      "flowchart",
      "sequence",
      "state",
      "journey",
      "architecture",
      "c4",
      "class",
      "er",
      "requirement",
      "git-graph",
      "packet",
      "gantt",
      "timeline",
      "kanban",
      "mindmap",
      "block",
      "pie",
      "quadrant",
      "radar",
      "sankey",
      "xy-chart",
      "treemap",
    ] as const;
    for (const id of blankMermaidIds) {
      const entry = DIAGRAM_CATALOG.find((item) => item.id === id);
      expect(entry?.format).toBe("mermaid");
      if (entry?.format !== "mermaid") continue;
      expect(entry.source).not.toContain("-->");
      expect(entry.source).not.toContain("participant ");
      expect(entry.source).not.toContain("Start");
      expect(entry.source).not.toContain("section ");
      expect(entry.source).not.toContain("Source Port");
      expect(entry.source).not.toContain("Enterprise");
      expect(entry.source).not.toContain("Search speed");
      expect(entry.source).not.toContain("Organic");
      expect(entry.source).not.toContain("Infrastructure");
      expect(entry.source).not.toContain("Q1");
      expect(entry.source).not.toContain("Security");
    }
    const sourceOnlyEntries = DIAGRAM_CATALOG.filter(
      (entry) => entry.format === "mermaid" && entry.sourceOnly,
    );
    expect(sourceOnlyEntries).toHaveLength(7);
    for (const entry of sourceOnlyEntries) {
      if (entry.format !== "mermaid") continue;
      // Source-only dialects have no visual editor, so every one ships with a
      // concise working multi-line example instead of an empty header line.
      expect(entry.source.trim().split("\n").length).toBeGreaterThanOrEqual(4);
    }
    expect(
      sourceOnlyEntries.find((entry) => entry.id === "venn")?.source,
    ).not.toContain('title "');
    const manifestPath = path.resolve(
      __dirname,
      "../../../../../../../..",
      "server/templates/diagrams/src/myoxus-mermaid-templates/manifest.source.json",
    );
    const shippedManifest = JSON.parse(readFileSync(manifestPath, "utf8")) as {
      diagram: { templates: Array<{ id: string; diagramType: string }> };
    };
    const shippedTypes = new Set(
      shippedManifest.diagram.templates.map((entry) => entry.diagramType),
    );
    for (const requiredType of [
      "flowchart",
      "sequenceDiagram",
      "gantt",
      "timeline",
      "kanban",
      "journey",
      "packet",
      "pie",
      "quadrantChart",
      "radar",
      "sankey",
      "xychart",
      "treemap",
    ]) {
      expect(shippedTypes.has(requiredType), requiredType).toBe(true);
    }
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
