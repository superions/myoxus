// SPDX-License-Identifier: AGPL-3.0-or-later
import type { MermaidClassModel } from "../../engine/class/index.js";
import {
  measureMermaidGfxText,
  resolveMermaidGfxProjectionTheme,
} from "../../mermaid-gfx-theme.js";
import type {
  MermaidVisualNode,
  MermaidVisualSubgraph,
} from "../runtime/gfx-model.js";
import { createMermaidVisualFamilyData } from "../runtime/gfx-family-data.js";
import { classProjectionBinding } from "./gfx-data.js";

export const CLASS_NAMESPACE_PADDING_X = 24;
export const CLASS_NAMESPACE_PADDING_BOTTOM = 24;
export const CLASS_NAMESPACE_EMPTY_GAP = 48;

export function classNamespaceHeaderHeight() {
  const typography = resolveMermaidGfxProjectionTheme().typography;
  return Math.max(48, Math.ceil(typography.lineHeight + 28));
}

export function classNamespaceProjection(
  model: MermaidClassModel,
  nodes: MermaidVisualNode[],
  hierarchical: boolean,
): MermaidVisualSubgraph[] {
  const ids = new Map(model.namespaces.map((n) => [n.id, n.sourceKey]));
  const typography = resolveMermaidGfxProjectionTheme().typography;
  const headerHeight = classNamespaceHeaderHeight();
  const visible = model.namespaces.filter((n) => hierarchical || n.explicit);
  const visibleByKey = new Map(visible.map((n) => [n.sourceKey, n]));
  const childrenByParentKey = new Map<string, string[]>();
  for (const namespace of visible) {
    const parentKey =
      hierarchical && namespace.parentId
        ? ids.get(namespace.parentId)
        : undefined;
    if (parentKey && visibleByKey.has(parentKey)) {
      childrenByParentKey.set(parentKey, [
        ...(childrenByParentKey.get(parentKey) ?? []),
        namespace.sourceKey,
      ]);
    }
  }
  const depth = (sourceKey: string) => {
    let result = 0;
    let current = visibleByKey.get(sourceKey);
    const seen = new Set<string>();
    while (current && !seen.has(current.sourceKey)) {
      seen.add(current.sourceKey);
      const parentKey =
        hierarchical && current.parentId
          ? ids.get(current.parentId)
          : undefined;
      if (!parentKey || !visibleByKey.has(parentKey)) break;
      result += 1;
      current = visibleByKey.get(parentKey);
    }
    return result;
  };

  const built = new Map<string, MermaidVisualSubgraph>();
  const emptyKeys: string[] = [];

  // Build populated namespaces deepest-first so outer namespaces cleanly enclose
  // inner namespace headers as well as direct class members.
  for (const namespace of [...visible].sort(
    (a, b) => depth(b.sourceKey) - depth(a.sourceKey),
  )) {
    const directNodes = nodes.filter((node) => {
      const id = classProjectionBinding(node)?.namespaceId;
      return (
        id === namespace.id ||
        (!hierarchical && Boolean(id?.startsWith(`${namespace.id}.`)))
      );
    });
    const allDescendantNodes = nodes.filter((node) => {
      const id = classProjectionBinding(node)?.namespaceId;
      return (
        id === namespace.id ||
        (hierarchical && Boolean(id?.startsWith(`${namespace.id}.`)))
      );
    });
    const childSubgraphs = (childrenByParentKey.get(namespace.sourceKey) ?? [])
      .map((key) => built.get(key))
      .filter((item): item is MermaidVisualSubgraph => Boolean(item));
    const title = hierarchical ? namespace.label : namespace.id;
    const minTitleWidth =
      measureMermaidGfxText(title, typography).width +
      CLASS_NAMESPACE_PADDING_X * 2;
    const contents = [...directNodes, ...childSubgraphs];
    if (!contents.length) {
      emptyKeys.push(namespace.sourceKey);
      continue;
    }
    const left =
      Math.min(...contents.map((item) => item.x)) - CLASS_NAMESPACE_PADDING_X;
    const top = Math.min(...contents.map((item) => item.y)) - headerHeight;
    const right = Math.max(
      left + Math.max(240, minTitleWidth),
      ...contents.map(
        (item) => item.x + item.width + CLASS_NAMESPACE_PADDING_X,
      ),
    );
    const bottom = Math.max(
      top + headerHeight + 80,
      ...contents.map(
        (item) => item.y + item.height + CLASS_NAMESPACE_PADDING_BOTTOM,
      ),
    );
    built.set(namespace.sourceKey, {
      id: namespace.sourceKey,
      title,
      parentId:
        hierarchical && namespace.parentId
          ? ids.get(namespace.parentId)
          : undefined,
      nodeIds: allDescendantNodes.map((n) => n.id),
      x: left,
      y: top,
      width: right - left,
      height: bottom - top,
      familyData: createMermaidVisualFamilyData("class", {
        kind: "namespace",
        sourceKey: namespace.sourceKey,
        sourceId: namespace.id,
      }),
    });
  }

  // Place empty namespaces in their own non-overlapping lane to the right of
  // existing classes and populated namespaces so they never sit behind classes.
  const occupied = [...nodes, ...built.values()];
  let emptyX = occupied.length
    ? Math.max(...occupied.map((item) => item.x + item.width)) +
      CLASS_NAMESPACE_EMPTY_GAP
    : 48;
  for (const namespace of visible) {
    if (!emptyKeys.includes(namespace.sourceKey)) continue;
    const title = hierarchical ? namespace.label : namespace.id;
    const width = Math.max(
      240,
      measureMermaidGfxText(title, typography).width +
        CLASS_NAMESPACE_PADDING_X * 2,
    );
    const height = Math.max(140, headerHeight + 92);
    built.set(namespace.sourceKey, {
      id: namespace.sourceKey,
      title,
      parentId:
        hierarchical && namespace.parentId
          ? ids.get(namespace.parentId)
          : undefined,
      nodeIds: [],
      x: emptyX,
      y: 48,
      width,
      height,
      familyData: createMermaidVisualFamilyData("class", {
        kind: "namespace",
        sourceKey: namespace.sourceKey,
        sourceId: namespace.id,
      }),
    });
    emptyX += width + CLASS_NAMESPACE_EMPTY_GAP;
  }

  return visible.map((namespace) => built.get(namespace.sourceKey)!);
}
