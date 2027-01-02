// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { FolderNode } from "../../modules/organize/entities/folder-node";
import { FolderStore } from "../../modules/organize/stores/folder";
import {
  Myoxus_WORKSPACE_DB_SCHEMA,
  type MyoxusWorkspaceDbSchema,
} from "../../modules/db/schema";
import type { WorkspaceDBService } from "../../modules/db/services/db";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import {
  createIdentifier,
  createORMClient,
  Framework,
  YjsDBAdapter,
} from "@myoxus/infra";
import type {
  DropTargetDropEvent,
  DropTargetGetFeedback,
} from "@myoxus/ui-facade";
import { BehaviorSubject } from "rxjs";
import { describe, expect, test, vi } from "vitest";
import { Doc as YDoc } from "yjs";

import {
  classifyFolderDropFile,
  extractDroppedFilesFromExternalSource,
  isCloudOnlyFolderDropKind,
} from "../../modules/organize/folder-file-drop";
import {
  applyFolderDrop,
  applySiblingEdgeDrop,
  canDropOnFolderNode,
  canDropOnOrganizeRoot,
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

  test("external drag-and-drop onto same or different folder never creates duplicate Organizer links", () => {
    const WorkspaceDBClient = createORMClient(Myoxus_WORKSPACE_DB_SCHEMA);
    const WorkspaceDBServiceForTest = createIdentifier<WorkspaceDBService>(
      "WorkspaceDBServiceForDndTest",
    );
    const foldersDoc = new YDoc({ guid: "db$folders" });
    const db = new WorkspaceDBClient(
      new YjsDBAdapter(Myoxus_WORKSPACE_DB_SCHEMA, {
        getDoc: () => foldersDoc,
      }),
    );
    const ready$ = new BehaviorSubject(true);
    const dbService = {
      workspaceId: "11111111-1111-4111-8111-111111111111",
      db: { folders: Object.assign(db.folders, { isReady$: ready$ }) },
      getWorkspaceDbDoc(_tableName: keyof MyoxusWorkspaceDbSchema & string) {
        return foldersDoc;
      },
    } as unknown as WorkspaceDBService;

    const framework = new Framework();
    framework.impl(WorkspaceDBServiceForTest, dbService);
    framework.store(FolderStore, [WorkspaceDBServiceForTest]);
    framework.entity(FolderNode, [FolderStore]);
    const store = framework.provider().get(FolderStore);

    const folderAId = store.createFolder(null, "Postgres Migration", "a0");
    const folderBId = store.createFolder(null, "Projekte", "a1");
    const folderA = framework.provider().createEntity(FolderNode, {
      id: folderAId,
    });
    const folderB = framework.provider().createEntity(FolderNode, {
      id: folderBId,
    });

    try {
      const externalDocDrop = {
        source: {
          data: {
            entity: { type: "doc", id: "ticket-text" },
            from: { at: "all-docs" },
          },
        },
        treeInstruction: null,
      } as unknown as DropTargetDropEvent<MyoxusDNDData>;

      // Drop into Folder A, drop again into Folder A, then drop into Folder B.
      applyFolderDrop(folderA, externalDocDrop);
      applyFolderDrop(folderA, externalDocDrop);
      expect(
        db.folders.find({ type: "doc", data: "ticket-text" }),
      ).toHaveLength(1);

      applyFolderDrop(folderB, externalDocDrop);
      const links = db.folders.find({ type: "doc", data: "ticket-text" });
      expect(links).toHaveLength(1);
      expect(links[0].parentId).toBe(folderBId);
    } finally {
      folderA.dispose();
      folderB.dispose();
      store.dispose();
      ready$.complete();
      foldersDoc.destroy();
    }
  });

  test("internal DnD predicates reject OS file drags so only explicit folder drop handlers admit them", () => {
    const folder = makeFolder("folder-1");
    const root = makeFolder("root");
    const osFileDrag = {
      source: { data: { externalFilesPresent: true } },
      treeInstruction: {
        type: "make-child",
        currentLevel: 1,
        indentPerLevel: 20,
      },
    } as unknown as DropTargetGetFeedback<MyoxusDNDData>;

    expect(canDropOnOrganizeRoot(osFileDrag)).toBe(false);
    expect(canDropOnFolderNode(folder, osFileDrag)).toBe(false);
    expect(canDropOnSiblingNode(folder, osFileDrag)).toBe(false);
    expect(canDropOnSiblingNode(root, osFileDrag, { isRootParent: true })).toBe(
      false,
    );
  });

  test("folder file-drop classifier handles supported extensions, extensionless MIMEs, and rejects directories", () => {
    expect(classifyFolderDropFile({ name: "Spec.docx", type: "" })).toBe(
      "text_doc",
    );
    expect(classifyFolderDropFile({ name: "Budget.xlsx", type: "" })).toBe(
      "xlsx",
    );
    expect(classifyFolderDropFile({ name: ".xlsx", type: "" })).toBeNull();
    expect(
      classifyFolderDropFile({
        name: "Budget",
        type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
      }),
    ).toBe("xlsx");
    expect(classifyFolderDropFile({ name: "Deck.ppsx", type: "" })).toBe(
      "pptx",
    );
    expect(classifyFolderDropFile({ name: "Freigabe.eml", type: "" })).toBe(
      "email",
    );
    expect(classifyFolderDropFile({ name: "Kunde.msg", type: "" })).toBe(
      "email",
    );
    expect(
      classifyFolderDropFile({ name: "Message", type: "message/rfc822" }),
    ).toBe("email");
    expect(
      classifyFolderDropFile({
        name: "Outlook",
        type: "application/vnd.ms-outlook",
      }),
    ).toBe("email");
    expect(classifyFolderDropFile({ name: ".eml", type: "" })).toBeNull();
    expect(isCloudOnlyFolderDropKind("email")).toBe(true);
    expect(
      classifyFolderDropFile({ name: "Notes", type: "text/markdown" }),
    ).toBe("markdown");
    expect(classifyFolderDropFile({ name: "Page", type: "text/html" })).toBe(
      "html",
    );
    expect(classifyFolderDropFile({ name: "Flow.mmd", type: "" })).toBe(
      "mermaid",
    );
    expect(classifyFolderDropFile({ name: "Process.bpmn", type: "" })).toBe(
      "bpmn",
    );
    expect(
      classifyFolderDropFile({ name: "Archive.zip", type: "" }),
    ).toBeNull();

    const file = new File(["# hi"], "notes.md", { type: "text/markdown" });
    const extracted = extractDroppedFilesFromExternalSource({
      items: [
        {
          kind: "file",
          webkitGetAsEntry: () => ({ isDirectory: true }),
          getAsFile: () => new File([], "dir"),
        } as unknown as DataTransferItem,
        {
          kind: "file",
          webkitGetAsEntry: () => ({ isDirectory: false }),
          getAsFile: () => file,
        } as unknown as DataTransferItem,
      ],
    });
    expect(extracted.directoryCount).toBe(1);
    expect(extracted.files).toEqual([file]);
  });
});
