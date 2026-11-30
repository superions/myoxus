// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { WorkspaceContentOperationMenuItems } from "@myoxus/core/components/workspace-content-operation/menu-items";
import { CollectionService } from "@myoxus/core/modules/collection";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { FavoriteService } from "@myoxus/core/modules/favorite";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import {
  type FolderLinkType,
  type FolderNode,
  OrganizeService,
} from "@myoxus/core/modules/organize";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import {
  canonicalPublicWorkspaceUrl,
  WorkspaceShareSettingService,
} from "@myoxus/core/modules/share-setting";
import { StructureTreeStateService } from "@myoxus/core/modules/structure-tree";
import { TagService } from "@myoxus/core/modules/tag";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import {
  WorkspaceService,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { WorkspaceContentOperationService } from "@myoxus/core/modules/workspace-content-operation";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import { WorkspaceContentResourceKindType } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  CloudWorkspaceIcon,
  CollectionsIcon,
  DatabaseIcon,
  DeleteIcon,
  EditIcon,
  FavoritedIcon,
  FavoriteIcon,
  FolderIcon,
  FolderOpenIcon,
  GlobeIcon,
  HomeIcon,
  LinkIcon,
  OpenInNewIcon,
  PageIcon,
  PlusIcon,
  PlusThickIcon,
  RemoveFolderIcon,
  TagIcon,
  TagsIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServiceOptional, useServices } from "@myoxus/infra";
import {
  InlineLink,
  MenuItem,
  MenuSeparator,
  MenuSub,
  notify,
  SidebarNavSectionHeading,
  StructureTreeColorIcon,
  StructureTreeLoading,
  Tooltip,
  useConfirmModal,
  VisuallyHidden,
} from "@myoxus/ui-facade";
import { Fragment, useCallback, useEffect, useMemo, useState } from "react";

import { StructureTreeDatabaseNode } from "./nodes/database";
import {
  CROSS_WORKSPACE_RESOURCE_KINDS,
  isCrossWorkspaceResourceKind,
  LinkedFolderNode,
} from "./nodes/folder/linked-folder";
import { useCreatePageInFolder } from "./nodes/folder/use-create-page-in-folder";
import {
  applyFolderDrop,
  applyOrganizeRootDrop,
  applySiblingEdgeDrop,
  canDropOnFolderNode,
  canDropOnOrganizeRoot,
} from "./tree-dnd";
import {
  type NodeOperation,
  resolveNodeActions,
  type StructureTreeNodeDropEffect,
  type StructureTreeNodeIcon,
  type TreeActionIconKey,
  type TreeActionItem,
  type TreeNodeDescriptor,
} from "./tree-model";
import { StructureTreeNode, StructureTreeRoot } from "./tree-row";

const NOOP_COLLAPSE = () => {};

const FolderClosedIcon: StructureTreeNodeIcon = ({
  className,
  collapsed,
  draggedOver,
  treeInstruction,
}) =>
  !collapsed ||
  (Boolean(draggedOver) && treeInstruction?.type === "make-child") ? (
    <FolderOpenIcon className={className} />
  ) : (
    <FolderIcon className={className} />
  );

const CollectionNodeIcon: StructureTreeNodeIcon = ({ className }) => (
  <CollectionsIcon className={className} />
);

const HomeNodeIcon: StructureTreeNodeIcon = ({ className }) => (
  <HomeIcon className={className} />
);

const CROSS_WORKSPACE_ICONS: Record<
  keyof typeof CROSS_WORKSPACE_RESOURCE_KINDS,
  StructureTreeNodeIcon
> = {
  collection: ({ className }) => <CollectionsIcon className={className} />,
  database: ({ className }) => <DatabaseIcon className={className} />,
  doc: ({ className }) => <PageIcon className={className} />,
  tag: ({ className }) => <TagIcon className={className} />,
};

const CloudWorkspaceNodeIcon: StructureTreeNodeIcon = ({ className }) => (
  <CloudWorkspaceIcon className={className} />
);

const CROSS_WORKSPACE_KIND_KEYS = {
  collection: "com.myoxus.workspace-content-operation.kind.collection",
  database: "com.myoxus.workspace-content-operation.kind.database",
  doc: "com.myoxus.workspace-content-operation.kind.document",
  tag: "com.myoxus.workspace-content-operation.kind.tag",
} as const;

const resolveRootDropEffect: StructureTreeNodeDropEffect = ({ source }) => {
  const type = source.data.entity?.type;
  if (type === "folder") return "move";
  if (
    type === "doc" ||
    type === "collection" ||
    type === "tag" ||
    type === "database"
  ) {
    return "link";
  }
  return undefined;
};

const ACTION_ICONS: Record<TreeActionIconKey, () => React.ReactNode> = {
  page: () => <PageIcon />,
  folder: () => <FolderIcon />,
  "open-tab": () => <OpenInNewIcon />,
  favorite: () => <FavoriteIcon />,
  favorited: () => <FavoritedIcon />,
  edit: () => <EditIcon />,
  "remove-folder": () => <RemoveFolderIcon />,
  delete: () => <DeleteIcon />,
};

function renderGroupedActionMenu(
  actions: readonly TreeActionItem[],
  extra?: React.ReactNode,
  createExtra?: React.ReactNode,
): React.ReactNode {
  const nonDangerSections: Array<TreeActionItem["section"]> = [
    "create",
    "manage",
  ];
  const nonDangerGroups = nonDangerSections
    .map((sec) => ({
      section: sec,
      items: actions.filter((a) => a.section === sec),
    }))
    .filter(
      (entry) =>
        entry.items.length > 0 || (entry.section === "create" && createExtra),
    );
  const dangerItems = actions.filter((a) => a.section === "danger");

  let renderedBefore = false;
  const separator = () => {
    if (!renderedBefore) {
      renderedBefore = true;
      return null;
    }
    return <MenuSeparator />;
  };

  return (
    <>
      {nonDangerGroups.map((group) => (
        <Fragment key={group.section}>
          {separator()}
          {group.items.map((item) => (
            <MenuItem
              key={item.id}
              type="default"
              prefixIcon={ACTION_ICONS[item.icon]()}
              data-testid={item.testId}
              onSelect={item.onSelect}
            >
              {item.label}
            </MenuItem>
          ))}
          {group.section === "create" ? createExtra : null}
        </Fragment>
      ))}
      {extra ? (
        <>
          {separator()}
          {extra}
        </>
      ) : null}
      {dangerItems.length > 0 ? (
        <>
          {separator()}
          {dangerItems.map((item) => (
            <MenuItem
              key={item.id}
              type={item.danger ? "danger" : "default"}
              prefixIcon={ACTION_ICONS[item.icon]()}
              data-testid={item.testId}
              onSelect={item.onSelect}
            >
              {item.label}
            </MenuItem>
          ))}
        </>
      ) : null}
    </>
  );
}

function useTreeCollapsed(path: string[]) {
  const { structureTreeStateService } = useServices({
    StructureTreeStateService,
  });
  const collapsed = useLiveData(structureTreeStateService.collapsed$(path));
  const setCollapsed = useCallback(
    (next: boolean) => structureTreeStateService.setCollapsed(path, next),
    [path, structureTreeStateService],
  );
  return [collapsed, setCollapsed] as const;
}

function CrossWorkspaceEntryRow({
  node,
  parentFolder,
  nodeType,
  targetWorkspaceId,
  targetId,
}: {
  node: FolderNode;
  parentFolder: FolderNode;
  nodeType: string;
  targetWorkspaceId: string;
  targetId: string;
}) {
  const t = useI18n();
  const { workspaceContentOperationService } = useServices({
    WorkspaceContentOperationService,
  });
  const workspacesService = useServiceOptional(WorkspacesService);
  const workspaces = useLiveData(workspacesService?.list.workspaces$) ?? [];
  const [denied, setDenied] = useState(false);
  const navigate = useNavigateHelper();
  const unavailable =
    t["com.myoxus.workspace-content-operation.error.target-denied"]();

  const targetWorkspace = workspaces.find((ws) => ws.id === targetWorkspaceId);
  const kindLabel =
    nodeType === "workspace"
      ? t["com.myoxus.settings.workspace"]()
      : isCrossWorkspaceResourceKind(nodeType)
        ? t[CROSS_WORKSPACE_KIND_KEYS[nodeType]]()
        : t["com.myoxus.workspace-content-operation.kind.unknown"]();
  const displayName =
    !denied && targetWorkspace?.name
      ? `${kindLabel} · ${targetWorkspace.name}`
      : kindLabel;

  const handleOpen = useCallback(async () => {
    try {
      if (nodeType === "workspace") {
        const owner =
          await workspaceContentOperationService.resolveWorkspaceHome(
            targetWorkspaceId,
          );
        if (owner) {
          navigate.jumpToWorkspaceOverview(owner);
          return;
        }
      } else if (isCrossWorkspaceResourceKind(nodeType)) {
        const resolved = await workspaceContentOperationService.resolveRedirect(
          {
            workspaceId: targetWorkspaceId,
            resource: {
              id: targetId,
              kind: CROSS_WORKSPACE_RESOURCE_KINDS[nodeType],
            },
          },
        );
        if (resolved) {
          navigate.jumpToWorkspaceResource(resolved);
          return;
        }
      }
    } catch {
      // Fall through to unavailable notification.
    }
    setDenied(true);
    notify.error({ title: unavailable });
  }, [
    navigate,
    nodeType,
    targetId,
    targetWorkspaceId,
    unavailable,
    workspaceContentOperationService,
  ]);

  const Icon: StructureTreeNodeIcon = isCrossWorkspaceResourceKind(nodeType)
    ? CROSS_WORKSPACE_ICONS[nodeType]
    : CloudWorkspaceNodeIcon;

  const operations = useMemo<NodeOperation[]>(
    () => [
      {
        index: 100,
        view: (
          <MenuItem
            type="danger"
            prefixIcon={<RemoveFolderIcon />}
            onSelect={() => node.delete()}
          >
            {t["com.myoxus.rootAppSidebar.organize.delete-from-folder"]()}
          </MenuItem>
        ),
      },
    ],
    [node, t],
  );

  return (
    <StructureTreeNode
      name={displayName}
      icon={Icon}
      collapsed
      collapsible={false}
      canAcceptChildDrop={false}
      postfix={<LinkIcon aria-hidden="true" />}
      operations={operations}
      onClick={() => void handleOpen()}
      onDrop={(data) => {
        if (node.id) applySiblingEdgeDrop(parentFolder, node.id, data);
      }}
      data-testid={`structure-tree-cross-workspace-${node.id}`}
    />
  );
}

function OrganizeDocRow({
  docId,
  node,
  parentFolder,
  parentPath,
}: {
  docId: string;
  node: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
}) {
  const t = useI18n();
  const {
    docsService,
    docDisplayMetaService,
    favoriteService,
    globalContextService,
    workbenchService,
  } = useServices({
    DocsService,
    DocDisplayMetaService,
    FavoriteService,
    GlobalContextService,
    WorkbenchService,
  });
  const { openConfirmModal } = useConfirmModal();
  const docRecord = useLiveData(docsService.list.doc$(docId));
  const trashed = useLiveData(docRecord?.trash$);
  const title = useLiveData(docDisplayMetaService.title$(docId));
  const DocIcon = useLiveData(docDisplayMetaService.icon$(docId));
  const RenderedDocIcon = useMemo<StructureTreeNodeIcon>(
    () =>
      function DocTreeNodeIcon({ className }) {
        return <DocIcon className={className} />;
      },
    [DocIcon],
  );
  const active =
    useLiveData(globalContextService.globalContext.docId.$) === docId;
  const isFavorite = useLiveData(
    favoriteService.favoriteList.isFavorite$("doc", docId),
  );
  const canTrash = useGuard("Doc_Trash", docId);

  const dndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: {
        entity: { type: "doc", id: docId },
        from: node.id
          ? { at: "structure-tree:organize:folder-node", nodeId: node.id }
          : undefined,
      },
      dropTarget: { at: "structure-tree:doc" },
    }),
    [docId, node.id],
  );

  const operations = useMemo<NodeOperation[]>(() => {
    const descriptor: TreeNodeDescriptor = {
      kind: "doc",
      id: docId,
      name: title,
      folderNode: node,
      inFolder: true,
      isFavorite: Boolean(isFavorite),
      canDelete: canTrash,
    };
    const items = resolveNodeActions(descriptor, {
      t,
      onOpenNewTab: () =>
        workbenchService.workbench.openDoc(docId, { at: "new-tab" }),
      onToggleFavorite: () => favoriteService.favoriteList.toggle("doc", docId),
      onRemoveFromFolder: () => node.delete(),
      onDelete: () => {
        openConfirmModal({
          title: t["com.myoxus.moveToTrash.confirmModal.title"](),
          description: t["com.myoxus.moveToTrash.confirmModal.description"]({
            title: title || t["Untitled"](),
          }),
          confirmText: t["com.myoxus.moveToTrash.confirmModal.confirm"](),
          cancelText: t["com.myoxus.moveToTrash.confirmModal.cancel"](),
          confirmButtonOptions: { variant: "error" as const },
          onConfirm: () => {
            docRecord?.moveToTrash();
          },
        });
      },
    });
    return [
      {
        index: 0,
        view: renderGroupedActionMenu(
          items,
          <WorkspaceContentOperationMenuItems
            selection={{
              type: "resources",
              resources: [
                {
                  id: docId,
                  kind: WorkspaceContentResourceKindType.Document,
                },
              ],
            }}
          />,
        ),
      },
    ];
  }, [
    canTrash,
    docId,
    docRecord,
    favoriteService,
    isFavorite,
    node,
    openConfirmModal,
    t,
    title,
    workbenchService,
  ]);

  if (!docRecord || trashed) return null;

  return (
    <StructureTreeNode
      name={title}
      icon={RenderedDocIcon}
      to={`/${docId}`}
      active={active}
      collapsed
      collapsible={false}
      canAcceptChildDrop={false}
      extractEmojiAsIcon
      dndData={dndData}
      operations={operations}
      onDrop={(data) => {
        if (node.id) applySiblingEdgeDrop(parentFolder, node.id, data);
      }}
      data-testid={`structure-tree-doc-${docId}`}
      data-structure-path={[...parentPath, `doc-${docId}`].join("/")}
    />
  );
}

function OrganizeCollectionRow({
  collectionId,
  node,
  parentFolder,
  parentPath,
}: {
  collectionId: string;
  node: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
}) {
  const t = useI18n();
  const { collectionService, favoriteService, workspaceDialogService } =
    useServices({
      CollectionService,
      FavoriteService,
      WorkspaceDialogService,
    });
  const { openConfirmModal } = useConfirmModal();
  const collection = useLiveData(collectionService.collection$(collectionId));
  const name = useLiveData(collection?.name$) ?? "";
  const isFavorite = useLiveData(
    favoriteService.favoriteList.isFavorite$("collection", collectionId),
  );
  const [renaming, setRenaming] = useState(false);

  const dndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: {
        entity: { type: "collection", id: collectionId },
        from: node.id
          ? { at: "structure-tree:organize:folder-node", nodeId: node.id }
          : undefined,
      },
      dropTarget: { at: "structure-tree:doc" },
    }),
    [collectionId, node.id],
  );

  const operations = useMemo<NodeOperation[]>(() => {
    const items = resolveNodeActions(
      {
        kind: "collection",
        id: collectionId,
        name,
        folderNode: node,
        inFolder: true,
        isFavorite: Boolean(isFavorite),
      },
      {
        t,
        onStartRename: () => setRenaming(true),
        onEditCollection: () =>
          workspaceDialogService.open("collection-editor", { collectionId }),
        onToggleFavorite: () =>
          favoriteService.favoriteList.toggle("collection", collectionId),
        onRemoveFromFolder: () => node.delete(),
        onDelete: () =>
          openConfirmModal({
            title: t["Delete"](),
            confirmText: t["Delete"](),
            cancelText: t["Cancel"](),
            confirmButtonOptions: { variant: "error" as const },
            onConfirm: () => {
              collectionService.deleteCollection(collectionId);
            },
          }),
      },
    );
    return [{ index: 0, view: renderGroupedActionMenu(items) }];
  }, [
    collectionId,
    collectionService,
    favoriteService,
    isFavorite,
    name,
    node,
    openConfirmModal,
    t,
    workspaceDialogService,
  ]);

  if (!collection) return null;

  const target = `/all?${new URLSearchParams({ collection: collectionId }).toString()}`;

  return (
    <StructureTreeNode
      name={name || t["Untitled"]()}
      icon={CollectionNodeIcon}
      to={target}
      collapsed
      collapsible={false}
      canAcceptChildDrop={false}
      renameable
      renaming={renaming}
      setRenaming={setRenaming}
      onRename={(next) =>
        collectionService.updateCollection(collectionId, { name: next })
      }
      explorerIconConfig={{ where: "collection", id: collectionId }}
      dndData={dndData}
      operations={operations}
      onDrop={(data) => {
        if (node.id) applySiblingEdgeDrop(parentFolder, node.id, data);
      }}
      data-testid={`structure-tree-collection-${collectionId}`}
      data-structure-path={[...parentPath, `collection-${collectionId}`].join(
        "/",
      )}
    />
  );
}

function OrganizeTagRow({
  tagId,
  node,
  parentFolder,
  parentPath,
}: {
  tagId: string;
  node: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
}) {
  const t = useI18n();
  const { tagService, favoriteService } = useServices({
    TagService,
    FavoriteService,
  });
  const { openConfirmModal } = useConfirmModal();
  const tag = useLiveData(tagService.tagList.tagByTagId$(tagId));
  const name = useLiveData(tag?.value$) ?? "";
  const color = useLiveData(tag?.color$);
  const isFavorite = useLiveData(
    favoriteService.favoriteList.isFavorite$("tag", tagId),
  );
  const [renaming, setRenaming] = useState(false);

  const TagDotIcon = useMemo<StructureTreeNodeIcon>(
    () =>
      function TagNodeIcon() {
        return color ? <StructureTreeColorIcon color={color} /> : <TagIcon />;
      },
    [color],
  );

  const dndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: {
        entity: { type: "tag", id: tagId },
        from: node.id
          ? { at: "structure-tree:organize:folder-node", nodeId: node.id }
          : undefined,
      },
      dropTarget: { at: "structure-tree:tag" },
    }),
    [node.id, tagId],
  );

  const operations = useMemo<NodeOperation[]>(() => {
    const items = resolveNodeActions(
      {
        kind: "tag",
        id: tagId,
        name,
        folderNode: node,
        inFolder: true,
        isFavorite: Boolean(isFavorite),
      },
      {
        t,
        onStartRename: () => setRenaming(true),
        onToggleFavorite: () =>
          favoriteService.favoriteList.toggle("tag", tagId),
        onRemoveFromFolder: () => node.delete(),
        onDelete: () =>
          openConfirmModal({
            title: t["Delete"](),
            confirmText: t["Delete"](),
            cancelText: t["Cancel"](),
            confirmButtonOptions: { variant: "error" as const },
            onConfirm: () => {
              tagService.tagList.deleteTagPermanently(tagId);
            },
          }),
      },
    );
    return [{ index: 0, view: renderGroupedActionMenu(items) }];
  }, [
    favoriteService,
    isFavorite,
    name,
    node,
    openConfirmModal,
    t,
    tagId,
    tagService,
  ]);

  if (!tag) return null;

  return (
    <StructureTreeNode
      name={name || t["Untitled"]()}
      icon={TagDotIcon}
      to={`/tag/${tagId}`}
      collapsed
      collapsible={false}
      canAcceptChildDrop={false}
      renameable
      renaming={renaming}
      setRenaming={setRenaming}
      onRename={(next) => tag.rename(next)}
      explorerIconConfig={{ where: "tag", id: tagId }}
      dndData={dndData}
      operations={operations}
      onDrop={(data) => {
        if (node.id) applySiblingEdgeDrop(parentFolder, node.id, data);
      }}
      data-testid={`structure-tree-tag-${tagId}`}
      data-structure-path={[...parentPath, `tag-${tagId}`].join("/")}
    />
  );
}

function OrganizeFolderBranch({
  folder,
  parentFolder,
  parentPath,
  initialRenamingId,
  onClearInitialRenaming,
}: {
  folder: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
  initialRenamingId: string | null;
  onClearInitialRenaming: () => void;
}) {
  const t = useI18n();
  const { favoriteService } = useServices({ FavoriteService });
  const workbenchService = useServiceOptional(WorkbenchService);
  const workspaceDialogService = useServiceOptional(WorkspaceDialogService);
  const createPageInFolder = useCreatePageInFolder();
  const folderId = folder.id ?? "";
  const path = useMemo(
    () => [...parentPath, `folder-${folderId}`],
    [folderId, parentPath],
  );
  const [collapsed, setCollapsed] = useTreeCollapsed(path);
  const name = useLiveData(folder.name$) || t["Untitled"]();
  const children = useLiveData(folder.sortedChildren$);
  const activeLocation = useLiveData(workbenchService?.workbench?.location$);
  const active =
    activeLocation?.pathname === "/overview" &&
    new URLSearchParams(activeLocation.search).get("folder") === folderId;
  const isFavorite = useLiveData(
    favoriteService.favoriteList.isFavorite$("folder", folderId),
  );
  const [renaming, setRenaming] = useState(false);
  const [newSubfolderId, setNewSubfolderId] = useState<string | null>(null);

  useEffect(() => {
    if (!folderId || initialRenamingId !== folderId) return;
    // Defer opening the rename popover past the triggering menu click and
    // parent Collapse mount frame so Floating UI measures a live anchor rect.
    const timer = window.setTimeout(() => setRenaming(true), 60);
    return () => window.clearTimeout(timer);
  }, [folderId, initialRenamingId]);

  const handleSetCollapsed = useCallback(
    (next: boolean) => {
      if (next) setNewSubfolderId(null);
      setCollapsed(next);
    },
    [setCollapsed],
  );

  const handleSetRenaming = useCallback(
    (next: boolean) => {
      setRenaming(next);
      if (!next && initialRenamingId === folderId) {
        onClearInitialRenaming();
      }
    },
    [folderId, initialRenamingId, onClearInitialRenaming],
  );

  const handleSyncFolderLinks = useCallback(
    (kind: "doc" | "collection" | "tag") => {
      if (!workspaceDialogService) return;
      const existingIds = children
        .filter((child) => child.type$.value === kind)
        .map((child) => child.data$.value)
        .filter((id): id is string => Boolean(id));
      const selector =
        kind === "doc"
          ? "doc-selector"
          : kind === "collection"
            ? "collection-selector"
            : "tag-selector";
      workspaceDialogService.open(
        selector,
        { init: existingIds },
        (selectedIds) => {
          if (selectedIds === undefined) return;
          const prevSet = new Set(existingIds);
          const nextSet = new Set(selectedIds);
          let mutated = false;
          for (const id of nextSet) {
            if (!prevSet.has(id)) {
              folder.createLink(kind, id, folder.indexAt("after"));
              mutated = true;
            }
          }
          for (const child of children) {
            const childId = child.data$.value;
            if (
              child.type$.value === kind &&
              childId &&
              !nextSet.has(childId)
            ) {
              child.delete();
              mutated = true;
            }
          }
          if (mutated) {
            setCollapsed(false);
          }
        },
      );
    },
    [children, folder, setCollapsed, workspaceDialogService],
  );

  const dndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: {
        entity: { type: "folder", id: folderId },
        from: { at: "structure-tree:organize:folder-node", nodeId: folderId },
      },
      dropTarget: { at: "structure-tree:organize:folder" },
    }),
    [folderId],
  );

  const resolveFolderDropEffect = useCallback<StructureTreeNodeDropEffect>(
    ({ source, treeInstruction }) => {
      const entity = source.data.entity;
      if (!entity) return undefined;
      if (
        treeInstruction?.type === "reorder-above" ||
        treeInstruction?.type === "reorder-below"
      ) {
        return entity.type === "folder" ||
          source.data.from?.at === "structure-tree:organize:folder-node"
          ? "move"
          : "link";
      }
      if (entity.type === "folder") {
        return folder.id === entity.id || folder.beChildOf(entity.id)
          ? undefined
          : "move";
      }
      if (source.data.from?.at === "structure-tree:organize:folder-node") {
        return "move";
      }
      return "link";
    },
    [folder],
  );

  const operations = useMemo<NodeOperation[]>(() => {
    const items = resolveNodeActions(
      {
        kind: "folder",
        id: folderId,
        name,
        folderNode: folder,
        isFavorite: Boolean(isFavorite),
      },
      {
        t,
        onCreateDoc: () => {
          setCollapsed(false);
          createPageInFolder(folder);
        },
        onCreateSubfolder: () => {
          setCollapsed(false);
          const created = folder.createFolder(
            t["com.myoxus.rootAppSidebar.organize.new-folders"](),
            folder.indexAt("before"),
          );
          if (typeof created === "string") setNewSubfolderId(created);
        },
        onAddDocs: workspaceDialogService
          ? () => handleSyncFolderLinks("doc")
          : undefined,
        onStartRename: () => setRenaming(true),
        onToggleFavorite: () =>
          favoriteService.favoriteList.toggle("folder", folderId),
        onDelete: () => {
          folder.delete();
          notify({
            title: t["com.myoxus.rootAppSidebar.organize.delete.notify-title"]({
              name,
            }),
            message:
              t["com.myoxus.rootAppSidebar.organize.delete.notify-message"](),
          });
        },
      },
    );
    const addOthersMenu = workspaceDialogService ? (
      <MenuSub
        triggerOptions={{ prefixIcon: <PlusThickIcon /> }}
        items={
          <>
            <MenuItem
              prefixIcon={<TagsIcon />}
              onSelect={() => handleSyncFolderLinks("tag")}
            >
              {t["com.myoxus.rootAppSidebar.organize.folder.add-tags"]()}
            </MenuItem>
            <MenuItem
              prefixIcon={<CollectionsIcon />}
              onSelect={() => handleSyncFolderLinks("collection")}
            >
              {t["com.myoxus.rootAppSidebar.organize.folder.add-collections"]()}
            </MenuItem>
          </>
        }
      >
        {t["com.myoxus.rootAppSidebar.organize.folder.add-others"]()}
      </MenuSub>
    ) : null;
    return [
      {
        index: 0,
        view: renderGroupedActionMenu(
          items,
          <WorkspaceContentOperationMenuItems
            selection={{ type: "folder", folderId, label: name }}
          />,
          addOthersMenu,
        ),
      },
    ];
  }, [
    createPageInFolder,
    favoriteService,
    folder,
    folderId,
    handleSyncFolderLinks,
    isFavorite,
    name,
    setCollapsed,
    t,
    workspaceDialogService,
  ]);

  const hasChildren = children.length > 0;
  const folderOverviewTo = `/overview?${new URLSearchParams({ folder: folderId })}`;

  return (
    <StructureTreeNode
      name={name}
      icon={FolderClosedIcon}
      to={folderOverviewTo}
      active={active}
      collapsed={!hasChildren || collapsed}
      collapsible={hasChildren}
      canAcceptChildDrop
      setCollapsed={handleSetCollapsed}
      extractEmojiAsIcon
      renameable
      renaming={renaming}
      setRenaming={handleSetRenaming}
      onRename={(next) => {
        const trimmed = next.trim();
        if (trimmed) folder.rename(trimmed);
      }}
      explorerIconConfig={{ where: "folder", id: folderId }}
      dndData={dndData}
      canDrop={(args) => canDropOnFolderNode(folder, args)}
      dropEffect={resolveFolderDropEffect}
      onDrop={(data) =>
        applyFolderDrop(folder, data, {
          parentFolder,
          onExpand: () => setCollapsed(false),
        })
      }
      operations={operations}
      data-testid={`structure-tree-folder-${folderId}`}
      data-structure-path={path.join("/")}
    >
      {children.map((child) => (
        <OrganizeChildDispatcher
          key={child.id ?? "root-child"}
          node={child}
          parentFolder={folder}
          parentPath={path}
          initialRenamingId={newSubfolderId}
          onClearInitialRenaming={() => setNewSubfolderId(null)}
        />
      ))}
    </StructureTreeNode>
  );
}

function OrganizeChildDispatcher({
  node,
  parentFolder,
  parentPath,
  initialRenamingId,
  onClearInitialRenaming,
}: {
  node: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
  initialRenamingId: string | null;
  onClearInitialRenaming: () => void;
}) {
  const type = useLiveData(node.type$);
  const dataId = useLiveData(node.data$);
  const targetWorkspaceId = useLiveData(node.targetWorkspaceId$);
  const t = useI18n();

  if (type === "folder") {
    return (
      <OrganizeFolderBranch
        folder={node}
        parentFolder={parentFolder}
        parentPath={parentPath}
        initialRenamingId={initialRenamingId}
        onClearInitialRenaming={onClearInitialRenaming}
      />
    );
  }

  if (type === "folder_link" && targetWorkspaceId && dataId) {
    return (
      <LinkedFolderNode
        treeNode={StructureTreeNode}
        workspaceId={targetWorkspaceId}
        folderId={dataId}
        operations={[
          {
            index: 100,
            view: (
              <MenuItem
                type="danger"
                prefixIcon={<RemoveFolderIcon />}
                onSelect={() => node.delete()}
              >
                {t["com.myoxus.rootAppSidebar.organize.delete-from-folder"]()}
              </MenuItem>
            ),
          },
        ]}
      />
    );
  }

  if (
    (type === "workspace" || targetWorkspaceId) &&
    targetWorkspaceId &&
    dataId
  ) {
    return (
      <CrossWorkspaceEntryRow
        node={node}
        parentFolder={parentFolder}
        nodeType={type}
        targetWorkspaceId={targetWorkspaceId}
        targetId={dataId}
      />
    );
  }

  if (!dataId) return null;

  if (type === "doc") {
    return (
      <OrganizeDocRow
        docId={dataId}
        node={node}
        parentFolder={parentFolder}
        parentPath={parentPath}
      />
    );
  }

  if (type === "collection") {
    return (
      <OrganizeCollectionRow
        collectionId={dataId}
        node={node}
        parentFolder={parentFolder}
        parentPath={parentPath}
      />
    );
  }

  if (type === "tag") {
    return (
      <OrganizeTagRow
        tagId={dataId}
        node={node}
        parentFolder={parentFolder}
        parentPath={parentPath}
      />
    );
  }

  if (type === "database") {
    return (
      <StructureTreeDatabaseNode
        databaseId={dataId}
        parentPath={parentPath}
        location={
          node.id
            ? { at: "structure-tree:organize:folder-node", nodeId: node.id }
            : undefined
        }
        onDrop={(data) => {
          if (node.id) applySiblingEdgeDrop(parentFolder, node.id, data);
        }}
        operations={[
          {
            index: 100,
            view: (
              <MenuItem
                type="danger"
                prefixIcon={<RemoveFolderIcon />}
                onSelect={() => node.delete()}
              >
                {t["com.myoxus.rootAppSidebar.organize.delete-from-folder"]()}
              </MenuItem>
            ),
          },
        ]}
      />
    );
  }

  return null;
}

const ORGANIZE_ROOT_PATH = ["organize"];

/**
 * Workspace folder hierarchy section rendered in the persistent left sidebar.
 * Hosts the Workspace Home root row, independent public-workspace badge link,
 * folder creation, and recursive data-driven folder branches.
 */
export function StructureTreeOrganizeTree({
  chrome = "folders",
  currentDocId,
}: {
  chrome?: "folders" | "organize";
  currentDocId?: string;
}) {
  const t = useI18n();
  const services = useServices({
    WorkspaceService,
    OrganizeService,
    WorkspaceShareSettingService,
    WorkspaceServerService,
    StructureTreeStateService,
  });
  const organizeService = services.organizeService;
  const structureTreeStateService = services.structureTreeStateService;
  const workspaceService = services.workspaceService;
  const workspaceServerService = services.workspaceServerService;
  const workspaceShareSettingService = services.workspaceShareSettingService;
  const globalContextService = useServiceOptional(GlobalContextService);
  const activeDocId =
    useLiveData(globalContextService?.globalContext.docId.$) ?? undefined;
  const resolvedDocId = currentDocId ?? activeDocId;
  const navigate = useNavigateHelper();
  const folderTree = organizeService.folderTree;
  const rootFolder = folderTree.rootFolder;
  const isLoading = useLiveData(folderTree.isLoading$);
  const rootChildren = useLiveData(rootFolder.sortedChildren$);
  const [createdFolderId, setCreatedFolderId] = useState<string | null>(null);

  useEffect(() => {
    if (
      !resolvedDocId ||
      typeof folderTree.folderPathForLinkedDoc !== "function"
    )
      return;
    const ancestorIds = folderTree.folderPathForLinkedDoc(resolvedDocId);
    let cursor = ORGANIZE_ROOT_PATH;
    for (const id of ancestorIds) {
      cursor = [...cursor, `folder-${id}`];
      structureTreeStateService.setCollapsed(cursor, false);
    }
  }, [folderTree, resolvedDocId, structureTreeStateService]);

  const sharePreview = workspaceShareSettingService?.sharePreview;
  const shareLoading = useLiveData(sharePreview?.isLoading$) ?? false;
  const shareError = useLiveData(sharePreview?.error$) ?? null;
  const publiclyAccessible =
    useLiveData(sharePreview?.publiclyAccessible$) ?? false;

  const workspaceId = workspaceService.workspace.id;
  const workspaceName =
    workspaceService.workspace.meta?.name ||
    t["com.myoxus.settings.workspace"]();
  const serverBaseUrl = workspaceServerService?.server?.baseUrl;

  const publicUrl =
    !shareLoading && !shareError && publiclyAccessible === true && serverBaseUrl
      ? canonicalPublicWorkspaceUrl({
          baseUrl: serverBaseUrl,
          workspaceId,
        })
      : null;

  const handleCreateRootFolder = useCallback(() => {
    const id = rootFolder.createFolder(
      t["com.myoxus.rootAppSidebar.organize.new-folders"](),
      rootFolder.indexAt("before"),
    );
    if (typeof id === "string") setCreatedFolderId(id);
    return id;
  }, [rootFolder, t]);

  const handleLinkDroppedOnRoot = useCallback(
    (entityType: FolderLinkType, entityId: string) => {
      const id = rootFolder.createFolder(
        t["com.myoxus.rootAppSidebar.organize.new-folders"](),
        rootFolder.indexAt("before"),
      );
      if (typeof id !== "string") return;
      const created = folderTree.folderNode$?.(id)?.value;
      created?.createLink(entityType, entityId, created.indexAt("after"));
    },
    [folderTree, rootFolder, t],
  );

  const canOrganize = useGuard("Workspace_Properties_Update");

  const rootOperations = useMemo<NodeOperation[]>(() => {
    const list: NodeOperation[] = [];
    if (canOrganize) {
      list.push({
        index: 0,
        view: (
          <MenuItem prefixIcon={<PlusIcon />} onSelect={handleCreateRootFolder}>
            {t["com.myoxus.rootAppSidebar.organize.empty.new-folders-button"]()}
          </MenuItem>
        ),
      });
    }
    if (publicUrl) {
      const globeLabel =
        t["com.myoxus.workspace-overview.public-status.globe"]();
      list.push({
        index: -1,
        inline: true,
        alwaysVisible: true,
        view: (
          <Tooltip content={globeLabel}>
            <InlineLink
              data-testid="workspace-public-root-link"
              href={publicUrl}
              target="_blank"
              rel="noopener noreferrer"
              onClick={(ev) => ev.stopPropagation()}
              prefix={<GlobeIcon aria-hidden="true" />}
            >
              <VisuallyHidden>{globeLabel}</VisuallyHidden>
            </InlineLink>
          </Tooltip>
        ),
      });
    }
    return list;
  }, [canOrganize, handleCreateRootFolder, publicUrl, t]);

  const rootDndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: {},
      dropTarget: { at: "structure-tree:organize:root" },
    }),
    [],
  );

  return (
    <div data-testid="structure-tree-organize">
      {chrome === "folders" ? (
        <SidebarNavSectionHeading>
          {t["com.myoxus.sidebar.hierarchy.folders"]()}
        </SidebarNavSectionHeading>
      ) : null}

      {isLoading ? (
        <StructureTreeLoading />
      ) : (
        <StructureTreeRoot density="compact">
          <StructureTreeNode
            name={workspaceName}
            icon={HomeNodeIcon}
            collapsed={false}
            setCollapsed={NOOP_COLLAPSE}
            collapsible={false}
            canAcceptChildDrop
            reorderable={false}
            dndData={rootDndData}
            canDrop={canDropOnOrganizeRoot}
            dropEffect={resolveRootDropEffect}
            onDrop={(data) =>
              applyOrganizeRootDrop(
                rootFolder,
                data,
                () => {
                  notify.error({
                    title:
                      t[
                        "com.myoxus.rootAppSidebar.organize.root-folder-only"
                      ](),
                  });
                },
                handleLinkDroppedOnRoot,
              )
            }
            onClick={() => navigate.jumpToWorkspaceOverview(workspaceId)}
            operations={rootOperations}
            data-testid={`structure-tree-workspace-${workspaceId}`}
          >
            {rootChildren.map((child) => (
              <OrganizeChildDispatcher
                key={child.id ?? "root-child"}
                node={child}
                parentFolder={rootFolder}
                parentPath={ORGANIZE_ROOT_PATH}
                initialRenamingId={createdFolderId}
                onClearInitialRenaming={() => setCreatedFolderId(null)}
              />
            ))}
          </StructureTreeNode>
        </StructureTreeRoot>
      )}
    </div>
  );
}
