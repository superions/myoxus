// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { ExplorerType } from "@myoxus/core/modules/explorer-icon/store/explorer-icon";
import type { FolderNode } from "@myoxus/core/modules/organize";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import type { useI18n } from "@myoxus/i18n";
import type {
  DropTargetDropEvent,
  DropTargetGetFeedback,
  DropTargetOptions,
  DropTargetTreeInstruction,
  IconData,
} from "@myoxus/ui-facade";
import {
  type ComponentType,
  createContext,
  type HTMLAttributes,
  type MouseEvent,
  type ReactNode,
} from "react";
import type { To } from "react-router";

/** Action slot rendered inline on a tree row or inside its overflow menu. */
export type NodeOperation = {
  index: number;
  view: ReactNode;
  inline?: boolean;
  alwaysVisible?: boolean;
};

export type StructureTreeNodeIcon = ComponentType<{
  className?: string;
  draggedOver?: boolean;
  treeInstruction?: DropTargetTreeInstruction | null;
  collapsed?: boolean;
}>;

export interface StructureTreeNodeDropEffectData {
  source: DropTargetGetFeedback<MyoxusDNDData>["source"];
  treeInstruction: DropTargetTreeInstruction | null;
}

export type StructureTreeDropEffectKind = "copy" | "move" | "link" | "import";

export type StructureTreeNodeDropEffect = (
  data: StructureTreeNodeDropEffectData,
) => StructureTreeDropEffectKind | undefined;

export interface ExplorerIconConfig {
  where: ExplorerType;
  id: string;
}

export interface BaseStructureTreeNodeProps extends Omit<
  HTMLAttributes<HTMLDivElement>,
  "children" | "onDrop"
> {
  children?: ReactNode;
  icon?: StructureTreeNodeIcon;
  name?: string;
  onClick?: () => void;
  to?: To;
  active?: boolean;
  highlighted?: boolean;
  disabled?: boolean;
  collapsed?: boolean;
  collapsible?: boolean;
  extractEmojiAsIcon?: boolean;
  setCollapsed: (collapsed: boolean) => void;
  operations?: NodeOperation[];
  postfix?: ReactNode;
  childrenOperations?: NodeOperation[];
  childrenPlaceholder?: ReactNode;
  linkComponent?: ComponentType<{ to: To; children?: ReactNode }>;
  renameable?: boolean;
  renaming?: boolean;
  onRename?: (newName: string) => void;
  setRenaming?: (renaming: boolean) => void;
  explorerIconConfig?: ExplorerIconConfig | null;
  onIconChange?: (icon?: IconData) => void;
  onRowClick?: (event: MouseEvent<HTMLElement>) => void;
}

export type CollapseChangeHandler = (nextCollapsed: boolean) => void;

export interface StructureTreeNodeProps extends Omit<
  BaseStructureTreeNodeProps,
  "onDrop" | "setCollapsed"
> {
  setCollapsed?: CollapseChangeHandler;
  canDrop?: DropTargetOptions<MyoxusDNDData>["canDrop"];
  canAcceptChildDrop?: boolean;
  dndData?: MyoxusDNDData;
  onDrop?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
  dropEffect?: StructureTreeNodeDropEffect;
  reorderable?: boolean;
  /** Enables a lazy document hover preview card when hovering the tree row. */
  hoverPreviewDocId?: string;
}

export type GenericStructureTreeNode = Pick<
  StructureTreeNodeProps,
  "canDrop" | "dropEffect" | "onDrop" | "operations" | "reorderable"
> & {
  parentPath: string[];
  location?: MyoxusDNDData["draggable"]["from"];
};

export interface StructureTreeContextValue {
  level: number;
  operations: NodeOperation[];
  registerChild: () => () => void;
}

export const StructureTreeContext = createContext<StructureTreeContextValue>({
  level: 0,
  operations: [],
  registerChild: () => () => {},
});

export type TreeNodeKind = "folder" | "doc" | "collection" | "tag";

export interface TreeNodeDescriptor {
  kind: TreeNodeKind;
  id: string;
  name: string;
  folderNode?: FolderNode;
  inFolder?: boolean;
  isFavorite?: boolean;
  canModify?: boolean;
  canDelete?: boolean;
}

export type TreeActionIconKey =
  | "page"
  | "workbook"
  | "textDoc"
  | "presentation"
  | "folder"
  | "open-tab"
  | "split"
  | "info"
  | "duplicate"
  | "favorite"
  | "favorited"
  | "edit"
  | "remove-folder"
  | "archive"
  | "delete";

export interface TreeActionItem {
  id: string;
  section: "create" | "manage" | "danger";
  label: string;
  icon: TreeActionIconKey;
  danger?: boolean;
  testId?: string;
  onSelect: () => void;
}

export interface TreeActionRuntime {
  t: ReturnType<typeof useI18n>;
  onCreateDoc?: () => void;
  onCreateTextDoc?: () => void;
  onCreateWorkbook?: () => void;
  onCreatePresentation?: () => void;
  onCreateSubfolder?: () => void;
  onAddDocs?: () => void;
  onOpenNewTab?: () => void;
  onOpenSplitView?: () => void;
  onPageInfo?: () => void;
  onDuplicate?: () => void;
  onStartRename?: () => void;
  onEditCollection?: () => void;
  onToggleFavorite?: () => void;
  onRemoveFromFolder?: () => void;
  onArchive?: () => void;
  onDelete?: () => void;
}

/**
 * Resolves the canonical context-menu action descriptors for any workspace
 * structure-tree node (`folder`, `doc`, `collection`, `tag`) from one table.
 */
export function resolveNodeActions(
  node: TreeNodeDescriptor,
  ctx: TreeActionRuntime,
): TreeActionItem[] {
  const { t } = ctx;
  const actions: TreeActionItem[] = [];

  if (node.kind === "folder") {
    if (ctx.onCreateDoc) {
      actions.push({
        id: "folder-new-doc",
        section: "create",
        label: t["com.myoxus.rootAppSidebar.organize.folder.new-doc"](),
        icon: "page",
        onSelect: ctx.onCreateDoc,
      });
    }
    if (ctx.onCreateTextDoc)
      actions.push({
        id: "folder-new-text-doc",
        section: "create",
        label: t["com.myoxus.text-doc.new"](),
        icon: "textDoc",
        onSelect: ctx.onCreateTextDoc,
      });
    if (ctx.onCreateWorkbook)
      actions.push({
        id: "folder-new-workbook",
        section: "create",
        label: t["com.myoxus.workbook.new"](),
        icon: "workbook",
        onSelect: ctx.onCreateWorkbook,
      });
    if (ctx.onCreatePresentation)
      actions.push({
        id: "folder-new-presentation",
        section: "create",
        label: t["com.myoxus.presentation.new"](),
        icon: "presentation",
        onSelect: ctx.onCreatePresentation,
      });
    if (ctx.onCreateSubfolder) {
      actions.push({
        id: "folder-new-subfolder",
        section: "create",
        label:
          t["com.myoxus.rootAppSidebar.organize.folder.create-subfolder"](),
        icon: "folder",
        onSelect: ctx.onCreateSubfolder,
      });
    }
    if (ctx.onAddDocs) {
      actions.push({
        id: "folder-add-docs",
        section: "create",
        label: t["com.myoxus.rootAppSidebar.organize.folder.add-docs"](),
        icon: "page",
        onSelect: ctx.onAddDocs,
      });
    }
  }

  if (node.kind === "collection" && ctx.onCreateDoc) {
    actions.push({
      id: "collection-new-doc",
      section: "create",
      label: t["New Page"](),
      icon: "page",
      onSelect: ctx.onCreateDoc,
    });
  }

  if (
    (node.kind === "doc" ||
      node.kind === "collection" ||
      node.kind === "tag") &&
    ctx.onOpenNewTab
  ) {
    actions.push({
      id: `${node.kind}-open-tab`,
      section: "create",
      label: t["com.myoxus.workbench.tab.page-menu-open"](),
      icon: "open-tab",
      onSelect: ctx.onOpenNewTab,
    });
  }

  if (
    (node.kind === "doc" ||
      node.kind === "collection" ||
      node.kind === "tag") &&
    ctx.onOpenSplitView
  ) {
    actions.push({
      id: `${node.kind}-open-split`,
      section: "create",
      label: t["com.myoxus.workbench.split-view.page-menu-open"](),
      icon: "split",
      onSelect: ctx.onOpenSplitView,
    });
  }

  if (ctx.onToggleFavorite) {
    actions.push({
      id: `${node.kind}-favorite`,
      section: "manage",
      label: node.isFavorite
        ? t["com.myoxus.rootAppSidebar.organize.folder-rm-favorite"]()
        : t["com.myoxus.rootAppSidebar.organize.folder-add-favorite"](),
      icon: node.isFavorite ? "favorited" : "favorite",
      onSelect: ctx.onToggleFavorite,
    });
  }

  if (node.kind === "doc" && ctx.onPageInfo) {
    actions.push({
      id: "doc-page-info",
      section: "manage",
      label: t["com.myoxus.page-properties.page-info.view"](),
      icon: "info",
      onSelect: ctx.onPageInfo,
    });
  }

  if (node.kind === "doc" && ctx.onDuplicate) {
    actions.push({
      id: "doc-duplicate",
      section: "manage",
      label: t["com.myoxus.header.option.duplicate"](),
      icon: "duplicate",
      onSelect: ctx.onDuplicate,
    });
  }

  if (node.kind === "collection" && ctx.onEditCollection) {
    actions.push({
      id: "collection-edit",
      section: "manage",
      label: t["Edit"](),
      icon: "edit",
      onSelect: ctx.onEditCollection,
    });
  }

  if (ctx.onStartRename && node.canModify !== false) {
    actions.push({
      id: `${node.kind}-rename`,
      section: "manage",
      label: t["Rename"](),
      icon: "edit",
      onSelect: ctx.onStartRename,
    });
  }

  if (node.inFolder && ctx.onRemoveFromFolder) {
    actions.push({
      id: `${node.kind}-remove-from-folder`,
      section: "danger",
      label: t["com.myoxus.rootAppSidebar.organize.delete-from-folder"](),
      icon: "remove-folder",
      onSelect: ctx.onRemoveFromFolder,
    });
  }

  if (ctx.onArchive && node.canDelete !== false) {
    actions.push({
      id: `${node.kind}-archive`,
      section: "danger",
      label: t["com.myoxus.tags.archive.action"](),
      icon: "archive",
      danger: true,
      testId: node.kind === "tag" ? "tag-archive-button" : undefined,
      onSelect: ctx.onArchive,
    });
  }

  if (ctx.onDelete && node.canDelete !== false) {
    actions.push({
      id: `${node.kind}-delete`,
      section: "danger",
      label:
        node.kind === "doc"
          ? t["com.myoxus.moveToTrash.title"]()
          : t["Delete"](),
      icon: "delete",
      danger: true,
      onSelect: ctx.onDelete,
    });
  }

  return actions;
}
