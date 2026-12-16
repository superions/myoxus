// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

/**
 * Pure metadata check kept dependency-free so core route shells can detect
 * Flowchart studio documents without statically bundling `@virgultum/block-mermaid`.
 */
export function isFlowchartStudioMeta(
  meta:
    | {
        readonly diagramFormat?: string;
        readonly diagramType?: string;
      }
    | null
    | undefined,
): boolean {
  return (
    meta?.diagramFormat === "mermaid" &&
    (meta.diagramType === "flowchart" || meta.diagramType === "flowchart-elk")
  );
}
