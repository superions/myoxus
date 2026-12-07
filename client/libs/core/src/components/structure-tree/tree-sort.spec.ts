// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";

import {
  computeTreeFilterVisibility,
  type FolderRowSnapshot,
  sortOrganizeItems,
} from "./tree-sort";

describe("sidebar organize tree sorting and filtering", () => {
  const sample = [
    {
      id: "doc-b",
      isFolder: false,
      name: "Beta Note",
      updatedAt: 200,
      createdAt: 100,
    },
    {
      id: "folder-z",
      isFolder: true,
      name: "Zeta",
      updatedAt: 0,
      createdAt: 0,
    },
    {
      id: "doc-a",
      isFolder: false,
      name: "Alpha Note",
      updatedAt: 500,
      createdAt: 300,
    },
    {
      id: "folder-a",
      isFolder: true,
      name: "Archive",
      updatedAt: 0,
      createdAt: 0,
    },
  ];

  test("preserves exact manual order in manual mode", () => {
    expect(
      sortOrganizeItems(sample, "manual", (i) => i).map((i) => i.id),
    ).toEqual(["doc-b", "folder-z", "doc-a", "folder-a"]);
  });

  test("sorts folders first and supports name-asc, name-desc, updated-desc and created-desc", () => {
    expect(
      sortOrganizeItems(sample, "name-asc", (i) => i).map((i) => i.id),
    ).toEqual(["folder-a", "folder-z", "doc-a", "doc-b"]);

    expect(
      sortOrganizeItems(sample, "name-desc", (i) => i).map((i) => i.id),
    ).toEqual(["folder-z", "folder-a", "doc-b", "doc-a"]);

    expect(
      sortOrganizeItems(sample, "updated-desc", (i) => i).map((i) => i.id),
    ).toEqual(["folder-a", "folder-z", "doc-a", "doc-b"]);

    expect(
      sortOrganizeItems(sample, "created-desc", (i) => i).map((i) => i.id),
    ).toEqual(["folder-a", "folder-z", "doc-a", "doc-b"]);
  });

  test("reveals ancestor folders of matching docs and keeps subtrees of matching folders", () => {
    const rows: FolderRowSnapshot[] = [
      { id: "f-root", parentId: null, type: "folder", data: "Projects" },
      { id: "f-child", parentId: "f-root", type: "folder", data: "Roadmap" },
      { id: "d-1", parentId: "f-child", type: "doc", data: "doc-1" },
      { id: "f-other", parentId: null, type: "folder", data: "Personal" },
      { id: "d-2", parentId: "f-other", type: "doc", data: "doc-2" },
    ];
    const titles: Record<string, string> = {
      "doc-1": "Q4 Architecture Spec",
      "doc-2": "Grocery List",
    };

    const byDoc = computeTreeFilterVisibility(
      rows,
      "arch",
      (row) => titles[row.data] ?? "",
    );
    expect([...byDoc.visibleFolderIds].sort()).toEqual(["f-child", "f-root"]);
    expect([...byDoc.matchedNodeIds]).toEqual(["d-1"]);

    const byFolder = computeTreeFilterVisibility(
      rows,
      "Personal",
      (row) => titles[row.data] ?? "",
    );
    expect([...byFolder.visibleFolderIds]).toEqual(["f-other"]);
    expect([...byFolder.matchedNodeIds]).toEqual(["d-2"]);
  });
});
