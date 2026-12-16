// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  MERMAID_FLOWCHART_SHAPES,
  mermaidShapeSyntaxLabel,
} from "@virgultum/block-mermaid";
import { describe, expect, test } from "vitest";
import {
  FLOWCHART_SEMANTIC_STYLES,
  FLOWCHART_SHAPE_GROUPS,
  isFlowchartStudioMeta,
} from "./shape-groups";
import { FlowchartAuthoringController } from "./controller";

describe("flowchart studio shape groups and metadata contracts", () => {
  test("partitions every Mermaid Flowchart shape into 4 semantic groups without duplicates or omissions", () => {
    expect(FLOWCHART_SHAPE_GROUPS.map((group) => group.id)).toEqual([
      "process",
      "decision",
      "data",
      "docs",
    ]);

    const grouped = FLOWCHART_SHAPE_GROUPS.flatMap((group) => group.shapes);
    expect(new Set(grouped).size).toBe(grouped.length);
    expect(new Set(grouped)).toEqual(new Set(MERMAID_FLOWCHART_SHAPES));
    const labels = grouped.map((shape) => mermaidShapeSyntaxLabel(shape));
    expect(new Set(labels).size).toBe(labels.length);
    for (const group of FLOWCHART_SHAPE_GROUPS) {
      expect(group.shapes).toContain(group.representativeShape);
    }
  });

  test("identifies only Mermaid Flowchart documents for Flowchart studio chrome", () => {
    expect(
      isFlowchartStudioMeta({
        diagramFormat: "mermaid",
        diagramType: "flowchart",
      }),
    ).toBe(true);
    expect(
      isFlowchartStudioMeta({
        diagramFormat: "mermaid",
        diagramType: "flowchart-elk",
      }),
    ).toBe(true);
    expect(
      isFlowchartStudioMeta({
        diagramFormat: "mermaid",
        diagramType: "sequence",
      }),
    ).toBe(false);
    expect(
      isFlowchartStudioMeta({
        diagramFormat: "bpmn",
        diagramType: "bpmn",
      }),
    ).toBe(false);
    expect(isFlowchartStudioMeta({})).toBe(false);
    expect(isFlowchartStudioMeta(null)).toBe(false);
  });

  test("exposes all 7 semantic style options and safe null-host snapshot", () => {
    expect(FLOWCHART_SEMANTIC_STYLES.map((entry) => entry.value)).toEqual([
      "",
      "neutral",
      "accent",
      "processing",
      "success",
      "warning",
      "error",
    ]);
    const controller = new FlowchartAuthoringController(null);
    const snap = controller.getSnapshot();
    expect(snap.hasOwner).toBe(false);
    expect(snap.direction).toBe("TD");
    expect(snap.nodeCount).toBe(0);
    expect(snap.selectionKind).toBe("none");
    expect(controller.applySource("flowchart TD\n")).toEqual({
      ok: false,
      error: "Read-only diagram",
    });
    controller.dispose();
  });
});
