// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";

import {
  buildHierarchicalTagTree,
  filterHierarchicalTagTree,
} from "./tag-tree";

describe("hierarchical tag explorer tree", () => {
  test("groups slash-delimited tags into nested branches with aggregated parent counts", () => {
    const tree = buildHierarchicalTagTree([
      { id: "t-1", name: "project/alpha", color: "tag.blue", count: 3 },
      { id: "t-2", name: "project/beta", color: "tag.green", count: 5 },
      { id: "t-3", name: "status/wip", color: "tag.yellow", count: 2 },
      { id: "t-4", name: "notes", color: "tag.grey", count: 4 },
    ]);

    expect(tree.map((node) => node.label)).toEqual([
      "notes",
      "project",
      "status",
    ]);

    const project = tree.find((node) => node.label === "project")!;
    expect(project.tagId).toBeNull();
    expect(project.count).toBe(8);
    expect(project.children.map((c) => [c.label, c.tagId, c.count])).toEqual([
      ["alpha", "t-1", 3],
      ["beta", "t-2", 5],
    ]);
  });

  test("preserves real parent tags when both parent and child tags exist", () => {
    const tree = buildHierarchicalTagTree([
      { id: "t-parent", name: "area", color: "tag.purple", count: 1 },
      { id: "t-child", name: "area/work", color: "tag.blue", count: 7 },
    ]);

    expect(tree).toHaveLength(1);
    expect(tree[0]!.tagId).toBe("t-parent");
    expect(tree[0]!.count).toBe(1);
    expect(tree[0]!.children[0]!.tagId).toBe("t-child");
  });

  test("filters nested tags while retaining matching ancestor paths", () => {
    const tree = buildHierarchicalTagTree([
      { id: "t-1", name: "project/alpha", color: "tag.blue", count: 3 },
      { id: "t-2", name: "project/beta", color: "tag.green", count: 5 },
      { id: "t-3", name: "notes", color: "tag.grey", count: 4 },
    ]);

    const filtered = filterHierarchicalTagTree(tree, "alp");
    expect(filtered).toHaveLength(1);
    expect(filtered[0]!.label).toBe("project");
    expect(filtered[0]!.children.map((c) => c.label)).toEqual(["alpha"]);
  });
});
