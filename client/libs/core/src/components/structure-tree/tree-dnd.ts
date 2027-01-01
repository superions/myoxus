// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { FolderLinkType, FolderNode } from "@myoxus/core/modules/organize";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import {
  type DropTargetDropEvent,
  type DropTargetGetFeedback,
  type DropTargetOptions,
  type DropTargetTreeInstruction,
  STRUCTURE_TREE_INDENT_PER_LEVEL,
  useDraggable,
  useDropTarget,
} from "@myoxus/ui-facade";
import {
  type FC,
  type PropsWithChildren,
  type RefObject,
  useId,
  useMemo,
} from "react";

const LINKABLE_ENTITY_TYPES = new Set<string>([
  "doc",
  "collection",
  "tag",
  "database",
]);

function isFolderLinkType(type: string): type is FolderLinkType {
  return LINKABLE_ENTITY_TYPES.has(type);
}

/** Determines whether a dragged payload can be dropped on the workspace root. */
export function canDropOnOrganizeRoot(
  data: DropTargetGetFeedback<MyoxusDNDData>,
): boolean {
  const entity = data.source.data.entity;
  if (!entity) return false;
  return entity.type === "folder" || isFolderLinkType(entity.type);
}

/**
 * Drops a dragged folder onto the workspace root without creating a duplicate
 * folder; preserves folder identity via fractional-index `moveHere`. When a
 * linkable entity (doc, tag, collection, database) is dropped on root and a
 * folder-link handler is supplied, delegates creation of a containing folder.
 */
export function applyOrganizeRootDrop(
  rootFolder: FolderNode,
  data: DropTargetDropEvent<MyoxusDNDData>,
  onUnsupportedDrop: () => void,
  onLinkDroppedOnRoot?: (type: FolderLinkType, id: string) => void,
): void {
  const entity = data.source.data.entity;
  if (!entity) return;
  if (entity.type === "folder") {
    rootFolder.moveHere(entity.id, rootFolder.indexAt("before"));
    return;
  }
  if (isFolderLinkType(entity.type) && onLinkDroppedOnRoot) {
    onLinkDroppedOnRoot(entity.type, entity.id);
    return;
  }
  onUnsupportedDrop();
}

/** Checks if a folder node can accept a dragged entity without forming cycles. */
export function canDropOnFolderNode(
  folder: FolderNode,
  data: DropTargetGetFeedback<MyoxusDNDData>,
  options: { isRootParent?: boolean } = {},
): boolean {
  const entity = data.source.data.entity;
  if (!entity) return false;
  const instruction = data.treeInstruction?.type;
  const isSiblingReorder =
    instruction === "reorder-above" || instruction === "reorder-below";
  if (isSiblingReorder && options.isRootParent && entity.type !== "folder") {
    return false;
  }
  if (entity.type === "folder") {
    if (instruction !== "reparent" && entity.id === folder.id) return false;
    if (folder.beChildOf(entity.id)) return false;
    return true;
  }
  return isFolderLinkType(entity.type);
}

/**
 * Checks whether a sibling row inside `parentFolder` can accept an edge-reorder
 * or reparent drop without forming cycles or violating the root-folder-only
 * invariant.
 */
export function canDropOnSiblingNode(
  parentFolder: FolderNode,
  data: DropTargetGetFeedback<MyoxusDNDData>,
  options: { isRootParent?: boolean } = {},
): boolean {
  const entity = data.source.data.entity;
  if (!entity) return false;
  const instruction = data.treeInstruction?.type;
  if (
    instruction !== "reorder-above" &&
    instruction !== "reorder-below" &&
    instruction !== "reparent"
  ) {
    return false;
  }
  if (
    (instruction === "reorder-above" || instruction === "reorder-below") &&
    options.isRootParent &&
    entity.type !== "folder"
  ) {
    return false;
  }
  if (entity.type === "folder") {
    if (parentFolder.id === entity.id || parentFolder.beChildOf(entity.id)) {
      return false;
    }
    return true;
  }
  return isFolderLinkType(entity.type);
}

/**
 * Applies a drop onto a folder or one of its sibling slots using the existing
 * fractional-indexing contract (`indexAt("before" | "after", targetId)`).
 */
export function applyFolderDrop(
  targetFolder: FolderNode,
  data: DropTargetDropEvent<MyoxusDNDData>,
  options: {
    parentFolder?: FolderNode;
    isRootParent?: boolean;
    onExpand?: () => void;
    onUnsupportedDrop?: () => void;
    onReparent?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
  } = {},
): void {
  const instruction = data.treeInstruction;
  const from = data.source.data.from;
  const entity = data.source.data.entity;
  if (!entity) return;

  if (instruction?.type === "reparent" && options.onReparent) {
    if (instruction.currentLevel === instruction.desiredLevel + 1) {
      options.onReparent({
        ...data,
        treeInstruction: {
          ...instruction,
          type: "reorder-below",
          currentLevel: instruction.desiredLevel,
        },
      });
    } else {
      options.onReparent({
        ...data,
        treeInstruction: {
          ...instruction,
          currentLevel: instruction.currentLevel - 1,
        },
      });
    }
    return;
  }

  const isReorder =
    (instruction?.type === "reorder-above" ||
      instruction?.type === "reorder-below") &&
    options.parentFolder &&
    targetFolder.id;

  if (isReorder && options.parentFolder && targetFolder.id) {
    if (options.isRootParent && entity.type !== "folder") {
      options.onUnsupportedDrop?.();
      return;
    }
    const position = instruction.type === "reorder-above" ? "before" : "after";
    const nextIndex = options.parentFolder.indexAt(position, targetFolder.id);
    if (from?.at === "structure-tree:organize:folder-node") {
      if (from.nodeId === targetFolder.id) return;
      options.parentFolder.moveHere(from.nodeId, nextIndex);
      return;
    }
    if (entity.type === "folder") {
      options.parentFolder.moveHere(entity.id, nextIndex);
      return;
    }
    if (isFolderLinkType(entity.type)) {
      options.parentFolder.createLink(entity.type, entity.id, nextIndex);
    }
    return;
  }

  const childIndex = targetFolder.indexAt("before");
  if (from?.at === "structure-tree:organize:folder-node") {
    if (
      from.nodeId === targetFolder.id ||
      targetFolder.beChildOf(from.nodeId)
    ) {
      return;
    }
    targetFolder.moveHere(from.nodeId, childIndex);
    options.onExpand?.();
    return;
  }
  if (entity.type === "folder") {
    if (entity.id === targetFolder.id || targetFolder.beChildOf(entity.id)) {
      return;
    }
    targetFolder.moveHere(entity.id, childIndex);
    options.onExpand?.();
    return;
  }
  if (isFolderLinkType(entity.type)) {
    targetFolder.createLink(entity.type, entity.id, childIndex);
    options.onExpand?.();
  }
}

/**
 * Reorders or inserts a dragged item relative to a non-folder child inside
 * `parentFolder` when edge-dropped above or below the row, or forwards reparent
 * instructions upward to the parent folder.
 */
export function applySiblingEdgeDrop(
  parentFolder: FolderNode,
  siblingNodeId: string,
  data: DropTargetDropEvent<MyoxusDNDData>,
  options: {
    isRootParent?: boolean;
    onUnsupportedDrop?: () => void;
    onReparent?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
  } = {},
): void {
  const instruction = data.treeInstruction;
  if (instruction?.type === "reparent" && options.onReparent) {
    if (instruction.currentLevel === instruction.desiredLevel + 1) {
      options.onReparent({
        ...data,
        treeInstruction: {
          ...instruction,
          type: "reorder-below",
          currentLevel: instruction.desiredLevel,
        },
      });
    } else {
      options.onReparent({
        ...data,
        treeInstruction: {
          ...instruction,
          currentLevel: instruction.currentLevel - 1,
        },
      });
    }
    return;
  }
  if (
    instruction?.type !== "reorder-above" &&
    instruction?.type !== "reorder-below"
  ) {
    return;
  }
  const from = data.source.data.from;
  const entity = data.source.data.entity;
  if (options.isRootParent && entity?.type !== "folder") {
    options.onUnsupportedDrop?.();
    return;
  }
  const position = instruction.type === "reorder-above" ? "before" : "after";
  const nextIndex = parentFolder.indexAt(position, siblingNodeId);
  if (from?.at === "structure-tree:organize:folder-node") {
    if (from.nodeId === siblingNodeId) return;
    parentFolder.moveHere(from.nodeId, nextIndex);
    return;
  }
  if (!entity) return;
  if (entity.type === "folder") {
    if (parentFolder.beChildOf(entity.id) || parentFolder.id === entity.id) {
      return;
    }
    parentFolder.moveHere(entity.id, nextIndex);
    return;
  }
  if (isFolderLinkType(entity.type)) {
    parentFolder.createLink(entity.type, entity.id, nextIndex);
  }
}

type TaggedTreeDndData = MyoxusDNDData & {
  draggable: { __cid?: string };
};

export interface TreeNodeDndOptions {
  dndData?: MyoxusDNDData;
  level: number;
  collapsible: boolean;
  collapsed: boolean;
  lastInGroup?: boolean;
  canAcceptChildDrop?: boolean;
  reorderable: boolean;
  canDrop?: DropTargetOptions<MyoxusDNDData>["canDrop"];
  onDrop?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
  onExpandOnHover?: () => void;
  onCancelExpandOnHover?: () => void;
}

export interface TreeNodeDndResult {
  dragRef: RefObject<HTMLElement | null>;
  dropTargetRef: RefObject<HTMLElement | null>;
  dragging: boolean;
  CustomDragPreview: FC<PropsWithChildren>;
  isDraggedOver: boolean;
  isSelfHover: boolean;
  draggedOverSource: DropTargetGetFeedback<MyoxusDNDData>["source"] | null;
  draggedOverPosition: { clientX: number; clientY: number } | null;
  treeInstruction: DropTargetTreeInstruction | null;
}

/** Isolates @myoxus/ui-facade draggable and tree drop-target wiring per row. */
export function useTreeNodeDnd({
  dndData,
  level,
  collapsible,
  collapsed,
  lastInGroup = false,
  canAcceptChildDrop,
  reorderable,
  canDrop,
  onDrop,
  onExpandOnHover,
  onCancelExpandOnHover,
}: TreeNodeDndOptions): TreeNodeDndResult {
  const rowCid = useId();
  const draggableData = dndData?.draggable;
  const dropTargetData = dndData?.dropTarget;
  const allowMakeChild = canAcceptChildDrop ?? collapsible;

  const { dragRef, dragging, CustomDragPreview } =
    useDraggable<TaggedTreeDndData>(
      () => ({
        data: draggableData ? { ...draggableData, __cid: rowCid } : undefined,
        canDrag: Boolean(draggableData?.entity),
        dragPreviewPosition: "pointer-outside",
      }),
      [draggableData, rowCid],
    );

  const treeOptions = useMemo(
    () => ({
      currentLevel: level,
      indentPerLevel: STRUCTURE_TREE_INDENT_PER_LEVEL,
      mode: !collapsed
        ? ("expanded" as const)
        : lastInGroup
          ? ("last-in-group" as const)
          : ("standard" as const),
      block: [
        ...(!reorderable
          ? (["reorder-above", "reorder-below", "reparent"] as const)
          : []),
        ...(!allowMakeChild ? (["make-child"] as const) : []),
      ],
    }),
    [allowMakeChild, collapsed, lastInGroup, level, reorderable],
  );

  const {
    dropTargetRef,
    draggedOver,
    draggedOverDraggable,
    draggedOverPosition,
    treeInstruction,
  } = useDropTarget<TaggedTreeDndData>(
    () => ({
      data: dropTargetData,
      allowExternal: true,
      canDrop: (args) => {
        if (!dropTargetData) return false;
        if (
          !args.source.data.externalFilesPresent &&
          !reorderable &&
          args.treeInstruction?.type &&
          args.treeInstruction.type !== "make-child"
        ) {
          return false;
        }
        if (typeof canDrop === "function") return canDrop(args);
        return canDrop ?? false;
      },
      onDrop: (data) => {
        onCancelExpandOnHover?.();
        if (
          data.source.data.__cid === rowCid &&
          data.treeInstruction?.type !== "reparent"
        ) {
          return;
        }
        onDrop?.(data);
      },
      onDragEnter: (args) => {
        if (
          collapsible &&
          collapsed &&
          (args.treeInstruction?.type === "make-child" ||
            Boolean(args.source.data.externalFilesPresent))
        ) {
          onExpandOnHover?.();
        }
      },
      onDragLeave: () => {
        onCancelExpandOnHover?.();
      },
      treeInstruction: treeOptions,
    }),
    [
      canDrop,
      collapsed,
      collapsible,
      dropTargetData,
      onCancelExpandOnHover,
      onDrop,
      onExpandOnHover,
      reorderable,
      rowCid,
      treeOptions,
    ],
  );

  const isSelfHover = draggedOverDraggable?.data.__cid === rowCid;
  const isExternalFilesHover = Boolean(
    draggedOver && draggedOverDraggable?.data.externalFilesPresent,
  );
  const resolvedTreeInstruction: DropTargetTreeInstruction | null = draggedOver
    ? isExternalFilesHover
      ? {
          type: "make-child",
          currentLevel: level,
          indentPerLevel: STRUCTURE_TREE_INDENT_PER_LEVEL,
        }
      : ((treeInstruction ?? null) as DropTargetTreeInstruction | null)
    : null;

  return {
    dragRef,
    dropTargetRef,
    dragging,
    CustomDragPreview,
    isDraggedOver: Boolean(draggedOver),
    isSelfHover,
    draggedOverSource: draggedOverDraggable ?? null,
    draggedOverPosition: draggedOverPosition ?? null,
    treeInstruction: resolvedTreeInstruction,
  };
}
