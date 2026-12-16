// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

/**
 * Pure metadata helpers kept strictly dependency-free so core route shells
 * (`detail-page.tsx`, `canvas-toolbar.tsx`, `selection-toolbar`, `zoom.tsx`)
 * can detect Diagram Studio documents without statically bundling
 * `@virgultum/block-mermaid`.
 */
export type DiagramStudioFamily =
  | "flowchart"
  | "sequence"
  | "architecture"
  | "c4"
  | "er"
  | "mindmap"
  | "state"
  | "class"
  | "requirement"
  | "block"
  | "gitgraph";

export type DiagramStudioMetaInput =
  | {
      readonly diagramFormat?: string;
      readonly diagramType?: string;
    }
  | null
  | undefined;

/**
 * Studio families currently backed by a dedicated two-row Edgeless Diagram
 * Studio Ribbon. Expanded wave-by-wave only when a family's full studio ribbon
 * and native Edgeless authoring pipeline are ready.
 */
export const ENABLED_DIAGRAM_STUDIO_FAMILIES: ReadonlySet<DiagramStudioFamily> =
  new Set<DiagramStudioFamily>([
    "flowchart",
    "sequence",
    "architecture",
    "c4",
    "er",
    "mindmap",
    "state",
    "class",
    "requirement",
    "block",
    "gitgraph",
  ]);

const STUDIO_FAMILY_BY_TYPE: Record<string, DiagramStudioFamily> = {
  flowchart: "flowchart",
  "flowchart-elk": "flowchart",
  sequence: "sequence",
  sequencediagram: "sequence",
  architecture: "architecture",
  "architecture-beta": "architecture",
  c4: "c4",
  c4context: "c4",
  c4container: "c4",
  c4component: "c4",
  c4dynamic: "c4",
  c4deployment: "c4",
  er: "er",
  erdiagram: "er",
  mindmap: "mindmap",
  state: "state",
  statediagram: "state",
  "statediagram-v2": "state",
  class: "class",
  classdiagram: "class",
  "classdiagram-v2": "class",
  requirement: "requirement",
  requirementdiagram: "requirement",
  block: "block",
  "block-beta": "block",
  "git-graph": "gitgraph",
  gitgraph: "gitgraph",
};

export function resolveDiagramStudioFamily(
  meta: DiagramStudioMetaInput,
): DiagramStudioFamily | null {
  if (meta?.diagramFormat !== "mermaid" || !meta.diagramType) {
    return null;
  }
  return STUDIO_FAMILY_BY_TYPE[meta.diagramType.toLowerCase()] ?? null;
}

export function isDiagramStudioMeta(meta: DiagramStudioMetaInput): boolean {
  const family = resolveDiagramStudioFamily(meta);
  return family !== null && ENABLED_DIAGRAM_STUDIO_FAMILIES.has(family);
}

export function isFlowchartStudioMeta(meta: DiagramStudioMetaInput): boolean {
  return resolveDiagramStudioFamily(meta) === "flowchart";
}
