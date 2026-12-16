// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  AlertTriangleIcon,
  ArrowShapeIcon,
  CircleIcon,
  CloudBubbleIcon,
  CodeBlockIcon,
  CrossedCircleIcon,
  CylinderIcon,
  DiamondIcon,
  FileIcon,
  FilesIcon,
  Flag2PanelIcon,
  FlashPanelIcon,
  GitBranchIcon,
  HexagonIcon,
  LayersIcon,
  LeftBracketIcon,
  ParallelogramIcon,
  RightBracketIcon,
  RoundedSquareIcon,
  ShapeIcon,
  SquareIcon,
  TagIcon,
  TextIcon,
  TimerIcon,
  TriangleIcon,
  WindowPanelIcon,
} from "@myoxus/icons/react";
import type {
  MermaidVisualNodeShape,
  MermaidVisualSemanticStyle,
} from "@virgultum/block-mermaid";
import { resolveMermaidGfxTheme } from "@virgultum/block-mermaid";

export type FlowchartShapeGroupId = "process" | "decision" | "data" | "docs";

export type FlowchartShapeGroup = {
  readonly id: FlowchartShapeGroupId;
  readonly labelKey:
    | "com.myoxus.flowchart.toolbar.group-process"
    | "com.myoxus.flowchart.toolbar.group-decision"
    | "com.myoxus.flowchart.toolbar.group-data"
    | "com.myoxus.flowchart.toolbar.group-docs";
  readonly titleKey:
    | "com.myoxus.flowchart.toolbar.group-process-title"
    | "com.myoxus.flowchart.toolbar.group-decision-title"
    | "com.myoxus.flowchart.toolbar.group-data-title"
    | "com.myoxus.flowchart.toolbar.group-docs-title";
  readonly representativeShape: MermaidVisualNodeShape;
  readonly shapes: readonly MermaidVisualNodeShape[];
};

/**
 * Exact 4-group semantic partition of all 51 Mermaid Flowchart shapes so users
 * reach any workflow shape group in a single click instead of scrolling a flat
 * ungrouped native select.
 */
export const FLOWCHART_SHAPE_GROUPS: readonly FlowchartShapeGroup[] = [
  {
    id: "process",
    labelKey: "com.myoxus.flowchart.toolbar.group-process",
    titleKey: "com.myoxus.flowchart.toolbar.group-process-title",
    representativeShape: "rect",
    shapes: [
      "rect",
      "rounded",
      "subroutine",
      "st-rect",
      "div-rect",
      "lin-rect",
      "tag-rect",
      "notch-rect",
      "delay",
      "fork",
      "sl-rect",
      "win-pane",
    ],
  },
  {
    id: "decision",
    labelKey: "com.myoxus.flowchart.toolbar.group-decision",
    titleKey: "com.myoxus.flowchart.toolbar.group-decision-title",
    representativeShape: "diamond",
    shapes: [
      "diamond",
      "stadium",
      "circle",
      "doublecircle",
      "f-circ",
      "fr-circ",
      "sm-circ",
      "cross-circ",
      "hexagon",
      "notch-pent",
      "trapezoid",
      "trap-b",
      "trap-t",
      "tri",
      "flip-tri",
      "hourglass",
    ],
  },
  {
    id: "data",
    labelKey: "com.myoxus.flowchart.toolbar.group-data",
    titleKey: "com.myoxus.flowchart.toolbar.group-data-title",
    representativeShape: "database",
    shapes: [
      "database",
      "datastore",
      "h-cyl",
      "lin-cyl",
      "bow-rect",
      "parallelogram",
      "lean-r",
      "lean-l",
      "cloud",
    ],
  },
  {
    id: "docs",
    labelKey: "com.myoxus.flowchart.toolbar.group-docs",
    titleKey: "com.myoxus.flowchart.toolbar.group-docs-title",
    representativeShape: "doc",
    shapes: [
      "doc",
      "docs",
      "lin-doc",
      "tag-doc",
      "asymmetric",
      "curv-trap",
      "flag",
      "brace",
      "brace-r",
      "braces",
      "text",
      "bang",
      "bolt",
      "odd",
    ],
  },
] as const;

export const FLOWCHART_FONT_SIZES = [
  10, 12, 14, 16, 18, 20, 24, 28, 32,
] as const;

export type FlowchartSemanticStyleEntry = {
  readonly value: MermaidVisualSemanticStyle | "";
  readonly labelKey:
    | "com.myoxus.editor.mermaid.option-default"
    | "com.myoxus.editor.mermaid.option-neutral"
    | "com.myoxus.editor.mermaid.option-accent"
    | "com.myoxus.editor.mermaid.option-processing"
    | "com.myoxus.editor.mermaid.option-success"
    | "com.myoxus.editor.mermaid.option-warning"
    | "com.myoxus.editor.mermaid.option-error";
};

export const FLOWCHART_SEMANTIC_STYLES: readonly FlowchartSemanticStyleEntry[] =
  [
    { value: "", labelKey: "com.myoxus.editor.mermaid.option-default" },
    { value: "neutral", labelKey: "com.myoxus.editor.mermaid.option-neutral" },
    { value: "accent", labelKey: "com.myoxus.editor.mermaid.option-accent" },
    {
      value: "processing",
      labelKey: "com.myoxus.editor.mermaid.option-processing",
    },
    { value: "success", labelKey: "com.myoxus.editor.mermaid.option-success" },
    { value: "warning", labelKey: "com.myoxus.editor.mermaid.option-warning" },
    { value: "error", labelKey: "com.myoxus.editor.mermaid.option-error" },
  ] as const;

export { isFlowchartStudioMeta } from "./studio-meta";

export function resolveFlowchartSemanticSwatch(
  style: MermaidVisualSemanticStyle | "",
): { fill: string; stroke: string; text: string } {
  try {
    const theme = resolveMermaidGfxTheme();
    switch (style) {
      case "neutral":
        return {
          fill: theme.surfaceColor,
          stroke: theme.secondaryTextColor,
          text: theme.textColor,
        };
      case "accent":
        return {
          fill: theme.secondarySurfaceColor,
          stroke: theme.primaryColor,
          text: theme.textColor,
        };
      case "processing":
        return {
          fill: theme.processingSurfaceColor,
          stroke: theme.processingColor,
          text: theme.textColor,
        };
      case "success":
        return {
          fill: theme.successSurfaceColor,
          stroke: theme.successColor,
          text: theme.textColor,
        };
      case "warning":
        return {
          fill: theme.warningSurfaceColor,
          stroke: theme.warningColor,
          text: theme.textColor,
        };
      case "error":
        return {
          fill: theme.errorSurfaceColor,
          stroke: theme.errorColor,
          text: theme.textColor,
        };
      default:
        return {
          fill: theme.surfaceColor,
          stroke: theme.borderColor,
          text: theme.textColor,
        };
    }
  } catch {
    return {
      fill: "var(--mantine-color-body)",
      stroke: "var(--mantine-color-default-border)",
      text: "var(--mantine-color-text)",
    };
  }
}

export function flowchartShapeIcon(shape: MermaidVisualNodeShape) {
  if (
    shape === "rect" ||
    shape === "lin-rect" ||
    shape === "notch-rect" ||
    shape === "sl-rect"
  ) {
    return <SquareIcon />;
  }
  if (shape === "st-rect") return <LayersIcon />;
  if (shape === "rounded" || shape === "stadium") return <RoundedSquareIcon />;
  if (shape === "diamond" || shape === "diam") return <DiamondIcon />;
  if (
    shape === "circle" ||
    shape === "doublecircle" ||
    shape === "f-circ" ||
    shape === "fr-circ" ||
    shape === "sm-circ"
  ) {
    return <CircleIcon />;
  }
  if (shape === "cross-circ") return <CrossedCircleIcon />;
  if (
    shape === "database" ||
    shape === "datastore" ||
    shape === "h-cyl" ||
    shape === "lin-cyl" ||
    shape === "bow-rect"
  ) {
    return <CylinderIcon />;
  }
  if (shape === "subroutine" || shape === "div-rect") {
    return <CodeBlockIcon />;
  }
  if (shape === "hexagon" || shape === "notch-pent") return <HexagonIcon />;
  if (shape === "parallelogram") return <ParallelogramIcon />;
  if (
    shape === "asymmetric" ||
    shape === "curv-trap" ||
    shape === "lean-l" ||
    shape === "lean-r" ||
    shape === "trap-b" ||
    shape === "trap-t" ||
    shape === "trapezoid"
  ) {
    return <ArrowShapeIcon />;
  }
  if (shape === "doc" || shape === "lin-doc" || shape === "tag-doc") {
    return <FileIcon />;
  }
  if (shape === "docs") return <FilesIcon />;
  if (shape === "cloud") return <CloudBubbleIcon />;
  if (shape === "bolt") return <FlashPanelIcon />;
  if (shape === "flag" || shape === "odd") return <Flag2PanelIcon />;
  if (shape === "fork") return <GitBranchIcon />;
  if (shape === "bang") return <AlertTriangleIcon />;
  if (shape === "brace") return <LeftBracketIcon />;
  if (shape === "brace-r" || shape === "braces") return <RightBracketIcon />;
  if (shape === "tag-rect") return <TagIcon />;
  if (shape === "text") return <TextIcon />;
  if (shape === "delay" || shape === "hourglass") return <TimerIcon />;
  if (shape === "tri" || shape === "flip-tri") return <TriangleIcon />;
  if (shape === "win-pane") return <WindowPanelIcon />;
  return <ShapeIcon />;
}
