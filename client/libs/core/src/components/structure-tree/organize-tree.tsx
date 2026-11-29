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
import { WorkspaceService } from "@myoxus/core/modules/workspace";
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
  HomeIcon,
  LinkIcon,
  OpenInNewIcon,
  PageIcon,
  RemoveFolderIcon,
  TagIcon,
  WebIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServices } from "@myoxus/infra";
import {
  MenuItem,
  MenuSeparator,
  notify,
  SidebarNavSectionLabel,
  StructureTreeColorIcon,
  StructureTreeLoading,
  useConfirmModal,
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
  type StructureTreeNodeIcon,
  type TreeActionIconKey,
  type TreeActionItem,
  type TreeNodeDescriptor,
} from "./tree-model";
import { StructureTreeNode, StructureTreeRoot } from "./tree-row";

const FolderClosedIcon: StructureTreeNodeIcon = ({ className, collapsed }) =>
  collapsed ? (
    <FolderIcon className={className} />
  ) : (
    <FolderOpenIcon className={className} />
  );

const CollectionNodeIcon: StructureTreeNodeIcon = ({ className }) => (
  <CollectionsIcon className={className} />
);

const HomeNodeIcon: StructureTreeNodeIcon = ({ className }) => (
  <HomeIcon className={className} />
);

const CROSS_WORKSPACE_ICONS = {
  collection: CollectionsIcon,
  database: DatabaseIcon,
  doc: PageIcon,
  tag: TagIcon,
} as const;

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
): React.ReactNode {
  const sections: Array<TreeActionItem["section"]> = [
    "create",
    "manage",
    "danger",
  ];
  const groups = sections
    .map((sec) => actions.filter((a) => a.section === sec))
    .filter((list) => list.length > 0);

  return (
    <>
      {groups.map((group, idx) => (
        <Fragment key={group[0]?.id ?? idx}>
          {idx > 0 ? <MenuSeparator /> : null}
          {group.map((item) => (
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
        </Fragment>
      ))}
      {extra ? (
        <>
          {groups.length > 0 ? <MenuSeparator /> : null}
          {extra}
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
  const navigate = useNavigateHelper();
  const unavailable =
    t["com.myoxus.workspace-content-operation.error.target-denied"]();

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
    : CloudWorkspaceIcon;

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
      name={
        nodeType === "workspace"
          ? t["com.myoxus.settings.workspace"]()
          : t["Untitled"]()
      }
      icon={Icon}
      collapsed
      collapsible={false}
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
      icon={DocIcon}
      to={`/${docId}`}
      active={active}
      collapsed
      collapsible={false}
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
  const createPageInFolder = useCreatePageInFolder();
  const folderId = folder.id ?? "";
  const path = useMemo(
    () => [...parentPath, `folder-${folderId}`],
    [folderId, parentPath],
  );
  const [collapsed, setCollapsed] = useTreeCollapsed(path);
  const name = useLiveData(folder.name$) || t["Untitled"]();
  const children = useLiveData(folder.sortedChildren$);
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

  const handleSetRenaming = useCallback(
    (next: boolean) => {
      setRenaming(next);
      if (!next && initialRenamingId === folderId) {
        onClearInitialRenaming();
      }
    },
    [folderId, initialRenamingId, onClearInitialRenaming],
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
    return [
      {
        index: 0,
        view: renderGroupedActionMenu(
          items,
          <WorkspaceContentOperationMenuItems
            selection={{ type: "folder", folderId }}
          />,
        ),
      },
    ];
  }, [
    createPageInFolder,
    favoriteService,
    folder,
    folderId,
    isFavorite,
    name,
    setCollapsed,
    t,
  ]);

  return (
    <StructureTreeNode
      name={name}
      icon={FolderClosedIcon}
      collapsed={collapsed}
      setCollapsed={setCollapsed}
      onClick={() => {
        setCollapsed(!collapsed);
      }}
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
      onDrop={(data) =>
        applyFolderDrop(folder, data, {
          parentFolder,
          onExpand: () => setCollapsed(false),
        })
      }
      operations={operations}
      childrenPlaceholder={t[
        "com.myoxus.rootAppSidebar.organize.empty-folder"
      ]()}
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
}: {
  chrome?: "folders" | "organize";
}) {
  const t = useI18n();
  const {
    organizeService,
    workspaceService,
    workspaceServerService,
    workspaceShareSettingService,
  } = useServices({
    OrganizeService,
    WorkspaceService,
    WorkspaceServerService,
    WorkspaceShareSettingService,
  });
  const navigate = useNavigateHelper();
  const rootFolder = organizeService.folderTree.rootFolder;
  const isLoading = useLiveData(organizeService.folderTree.isLoading$);
  const rootChildren = useLiveData(rootFolder.sortedChildren$);
  const [collapsed, setCollapsed] = useTreeCollapsed(ORGANIZE_ROOT_PATH);
  const [createdFolderId, setCreatedFolderId] = useState<string | null>(null);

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
    setCollapsed(false);
    const id = rootFolder.createFolder(
      t["com.myoxus.rootAppSidebar.organize.new-folders"](),
      rootFolder.indexAt("before"),
    );
    if (typeof id === "string") setCreatedFolderId(id);
  }, [rootFolder, setCollapsed, t]);

  const canOrganize = useGuard("Workspace_Properties_Update");

  const rootOperations = useMemo<NodeOperation[]>(
    () =>
      canOrganize
        ? [
            {
              index: 0,
              view: (
                <MenuItem
                  prefixIcon={<FolderIcon />}
                  onSelect={handleCreateRootFolder}
                >
                  {t["com.myoxus.rootAppSidebar.organize.new-folders"]()}
                </MenuItem>
              ),
            },
          ]
        : [],
    [canOrganize, handleCreateRootFolder, t],
  );

  const rootDndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: {},
      dropTarget: { at: "structure-tree:organize:root" },
    }),
    [],
  );

  const publicGlobe = publicUrl ? (
    <a
      href={publicUrl}
      target="_blank"
      rel="noopener noreferrer"
      aria-label={t["com.myoxus.workspace-overview.public-status.globe"]()}
      onClick={(ev) => ev.stopPropagation()}
      onKeyDown={(ev) => ev.stopPropagation()}
    >
      <WebIcon />
    </a>
  ) : undefined;

  return (
    <div data-testid="structure-tree-organize">
      {chrome === "folders" ? (
        <SidebarNavSectionLabel>
          {t["com.myoxus.sidebar.hierarchy.folders"]()}
        </SidebarNavSectionLabel>
      ) : null}

      {isLoading ? (
        <StructureTreeLoading />
      ) : (
        <StructureTreeRoot>
          <StructureTreeNode
            name={workspaceName}
            icon={HomeNodeIcon}
            collapsed={collapsed}
            setCollapsed={setCollapsed}
            collapsible={rootChildren.length > 0}
            reorderable={false}
            dndData={rootDndData}
            canDrop={canDropOnOrganizeRoot}
            onDrop={(data) =>
              applyOrganizeRootDrop(rootFolder, data, () => {
                notify.error({
                  title:
                    t["com.myoxus.rootAppSidebar.organize.root-folder-only"](),
                });
              })
            }
            onClick={() => navigate.jumpToWorkspaceOverview(workspaceId)}
            postfix={publicGlobe}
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
