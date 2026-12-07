// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { fuzzyMatchText } from "@myoxus/core/utils/fuzzy-match";
import type { TagColorRole } from "@myoxus/ui-facade";

export interface FlatTagInput {
  readonly id: string;
  readonly name: string;
  readonly color: TagColorRole;
  readonly count?: number;
}

export interface HierarchicalTagNode {
  /** Full slash-delimited path (e.g. `project/alpha`). */
  readonly path: string;
  /** Display segment label (e.g. `alpha`). */
  readonly label: string;
  /** Real workspace tag ID when this node corresponds to an actual tag. */
  readonly tagId: string | null;
  readonly color: TagColorRole;
  /** Direct count on this tag (if real) or aggregated count across descendants. */
  readonly count: number | undefined;
  readonly children: HierarchicalTagNode[];
}

interface MutableTagNode {
  path: string;
  label: string;
  tagId: string | null;
  color: TagColorRole;
  ownCount: number | undefined;
  children: Map<string, MutableTagNode>;
}

/**
 * Builds an Obsidian-style hierarchical tag tree by splitting `/` nested tag
 * names (e.g. `project/alpha`, `project/beta` -> `project` -> `alpha`, `beta`).
 * Flat tags without `/` stay top-level.
 */
export function buildHierarchicalTagTree(
  tags: readonly FlatTagInput[],
): HierarchicalTagNode[] {
  const roots = new Map<string, MutableTagNode>();

  for (const tag of tags) {
    const rawName = tag.name.trim();
    if (!rawName) continue;
    const segments = rawName
      .split("/")
      .map((segment) => segment.trim())
      .filter(Boolean);
    if (segments.length === 0) continue;

    let level = roots;
    let currentPath = "";
    for (let i = 0; i < segments.length; i += 1) {
      const segment = segments[i]!;
      currentPath = currentPath ? `${currentPath}/${segment}` : segment;
      const key = segment.toLocaleLowerCase();
      let node = level.get(key);
      if (!node) {
        node = {
          path: currentPath,
          label: segment,
          tagId: null,
          color: tag.color,
          ownCount: undefined,
          children: new Map(),
        };
        level.set(key, node);
      }
      if (i === segments.length - 1) {
        node.tagId = tag.id;
        node.color = tag.color;
        node.ownCount = tag.count;
      }
      level = node.children;
    }
  }

  const finalize = (map: Map<string, MutableTagNode>): HierarchicalTagNode[] =>
    [...map.values()]
      .sort((a, b) =>
        a.label.localeCompare(b.label, undefined, {
          numeric: true,
          sensitivity: "base",
        }),
      )
      .map((node) => {
        const children = finalize(node.children);
        let count = node.ownCount;
        if (count === undefined && children.length > 0) {
          const childCounts = children
            .map((child) => child.count)
            .filter((val): val is number => typeof val === "number");
          if (childCounts.length > 0) {
            count = childCounts.reduce((acc, val) => acc + val, 0);
          }
        }
        return {
          path: node.path,
          label: node.label,
          tagId: node.tagId,
          color: node.color,
          count,
          children,
        };
      });

  return finalize(roots);
}

/** Filters a hierarchical tag tree using fuzzy matching on full path or segment label. */
export function filterHierarchicalTagTree(
  nodes: readonly HierarchicalTagNode[],
  query: string,
): HierarchicalTagNode[] {
  const trimmed = query.trim();
  if (!trimmed) return [...nodes];
  const filtered: HierarchicalTagNode[] = [];
  for (const node of nodes) {
    const selfMatched = fuzzyMatchText(node.path, trimmed).matched;
    const matchedChildren = filterHierarchicalTagTree(node.children, trimmed);
    if (selfMatched) {
      filtered.push(node);
    } else if (matchedChildren.length > 0) {
      filtered.push({
        ...node,
        children: matchedChildren,
      });
    }
  }
  return filtered;
}
