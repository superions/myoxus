// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { FolderNode } from "@myoxus/core/modules/organize";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import type {
  DropTargetDropEvent,
  DropTargetGetFeedback,
} from "@myoxus/ui-facade";
import { describe, expect, test, vi } from "vitest";

import {
  applyFolderDrop,
  applySiblingEdgeDrop,
  canDropOnFolderNode,
  canDropOnSiblingNode,
} from "./tree-dnd";
import { resolveNodeActions } from "./tree-model";

const t = new Proxy(
  {},
  {
    get: (_target, key: string) => () => key,
  },
) as never;

function makeFolder(id: string): FolderNode {
  return {
    id,
    beChildOf: vi.fn(() => false),
    indexAt: vi.fn((pos: string, target?: string) => `${pos}:${target ?? ""}`),
    moveHere: vi.fn(),
    createLink: vi.fn(),
  } as unknown as FolderNode;
}

describe("Structure-tree actions & DnD invariants (FIX-A3)", () => {
  test("doc actions restore inline rename, page info, duplicate and split view; tag actions use reversible archive", () => {
    const docActions = resolveNodeActions(
      {
        kind: "doc",
        id: "doc-1",
        name: "Spec",
        inFolder: true,
        canModify: true,
        canDelete: true,
      },
      {
        t,
        onOpenNewTab: vi.fn(),
        onOpenSplitView: vi.fn(),
        onPageInfo: vi.fn(),
        onDuplicate: vi.fn(),
        onStartRename: vi.fn(),
        onToggleFavorite: vi.fn(),
        onRemoveFromFolder: vi.fn(),
        onDelete: vi.fn(),
      },
    );
    expect(docActions.map((a) => a.id)).toEqual([
      "doc-open-tab",
      "doc-open-split",
      "doc-favorite",
      "doc-page-info",
      "doc-duplicate",
      "doc-rename",
      "doc-remove-from-folder",
      "doc-delete",
    ]);

    const tagActions = resolveNodeActions(
      {
        kind: "tag",
        id: "tag-1",
        name: "Urgent",
        inFolder: true,
        canModify: true,
        canDelete: true,
      },
      {
        t,
        onStartRename: vi.fn(),
        onRemoveFromFolder: vi.fn(),
        onArchive: vi.fn(),
      },
    );
    const archiveAction = tagActions.find((a) => a.id === "tag-archive");
    expect(archiveAction?.testId).toBe("tag-archive-button");
    expect(tagActions.find((a) => a.id === "tag-delete")).toBeUndefined();
  });

  test("enforces root-folder-only invariant for sibling reorder under rootFolder", () => {
    const folder = makeFolder("folder-1");
    const root = makeFolder("root");
    const docDrop = {
      source: { data: { entity: { type: "doc", id: "doc-1" } } },
      treeInstruction: {
        type: "reorder-below",
        currentLevel: 1,
        indentPerLevel: 20,
      },
    } as unknown as DropTargetGetFeedback<MyoxusDNDData>;
    const folderDrop = {
      source: { data: { entity: { type: "folder", id: "folder-2" } } },
      treeInstruction: {
        type: "reorder-below",
        currentLevel: 1,
        indentPerLevel: 20,
      },
    } as unknown as DropTargetGetFeedback<MyoxusDNDData>;

    expect(canDropOnFolderNode(folder, docDrop, { isRootParent: true })).toBe(
      false,
    );
    expect(
      canDropOnFolderNode(folder, folderDrop, { isRootParent: true }),
    ).toBe(true);
    expect(canDropOnSiblingNode(root, docDrop, { isRootParent: true })).toBe(
      false,
    );
    expect(canDropOnSiblingNode(root, folderDrop, { isRootParent: true })).toBe(
      true,
    );

    const onUnsupportedDrop = vi.fn();
    applyFolderDrop(
      folder,
      docDrop as unknown as DropTargetDropEvent<MyoxusDNDData>,
      {
        parentFolder: root,
        isRootParent: true,
        onUnsupportedDrop,
      },
    );
    expect(onUnsupportedDrop).toHaveBeenCalledTimes(1);
    expect(root.createLink).not.toHaveBeenCalled();
  });

  test("bubbles reparent instructions upward so users can outdent items out of subfolders", () => {
    const childFolder = makeFolder("child-folder");
    const parentFolder = makeFolder("parent-folder");
    const onReparent = vi.fn();

    const oneLevelUp = {
      source: {
        data: {
          entity: { type: "doc", id: "doc-1" },
          from: { at: "structure-tree:organize:folder-node", nodeId: "node-1" },
        },
      },
      treeInstruction: {
        type: "reparent",
        currentLevel: 2,
        desiredLevel: 1,
        indentPerLevel: 20,
      },
    } as unknown as DropTargetDropEvent<MyoxusDNDData>;

    applySiblingEdgeDrop(parentFolder, "node-1", oneLevelUp, { onReparent });
    expect(onReparent).toHaveBeenCalledWith(
      expect.objectContaining({
        treeInstruction: expect.objectContaining({
          type: "reorder-below",
          currentLevel: 1,
        }),
      }),
    );

    const twoLevelsUp = {
      ...oneLevelUp,
      treeInstruction: {
        type: "reparent",
        currentLevel: 3,
        desiredLevel: 1,
        indentPerLevel: 20,
      },
    } as unknown as DropTargetDropEvent<MyoxusDNDData>;

    onReparent.mockClear();
    applyFolderDrop(childFolder, twoLevelsUp, { parentFolder, onReparent });
    expect(onReparent).toHaveBeenCalledWith(
      expect.objectContaining({
        treeInstruction: expect.objectContaining({
          type: "reparent",
          currentLevel: 2,
          desiredLevel: 1,
        }),
      }),
    );
  });
});
