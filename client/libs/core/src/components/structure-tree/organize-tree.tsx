// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Import } from "@myoxus/core/components/page-list/operation-menu-items/import";
import { useCreatePresentation } from "@myoxus/core/components/page-list/use-create-presentation";
import { useCreateTextDoc } from "@myoxus/core/components/page-list/use-create-text-doc";
import { useCreateWorkbook } from "@myoxus/core/components/page-list/use-create-workbook";
import { registerMyoxusCommand } from "@myoxus/core/commands";
import { useGuard } from "@myoxus/core/components/guard";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import {
  useWorkspaceTagCommands,
  WorkspaceTagsMenuEditor,
} from "@myoxus/core/components/tags";
import { WorkspaceContentOperationMenuItems } from "@myoxus/core/components/workspace-content-operation/menu-items";
import {
  type Collection,
  CollectionService,
} from "@myoxus/core/modules/collection";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { FavoriteService } from "@myoxus/core/modules/favorite";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { JournalService } from "@myoxus/core/modules/journal";
import {
  type ExtractedDroppedFiles,
  type FolderLinkType,
  type FolderNode,
  OrganizeService,
  useFolderFileDrop,
} from "@myoxus/core/modules/organize";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import {
  canonicalPublicWorkspaceUrl,
  WorkspaceShareSettingService,
} from "@myoxus/core/modules/share-setting";
import { GlobalState } from "@myoxus/core/modules/storage";
import { StructureTreeStateService } from "@myoxus/core/modules/structure-tree";
import { type Tag, TagService } from "@myoxus/core/modules/tag";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import {
  WorkspaceService,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { WorkspaceContentOperationService } from "@myoxus/core/modules/workspace-content-operation";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import { UserFriendlyError } from "@myoxus/error";
import {
  deleteFolderMutation,
  WorkspaceContentResourceKindType,
  workspaceOverviewSettingsQuery,
  type WorkspaceOverviewSettingsQuery,
} from "@myoxus/graphql";
import { useSWRConfig } from "swr";
import { useI18n } from "@myoxus/i18n";
import {
  ArchiveIcon,
  CloudWorkspaceIcon,
  CollapseIcon,
  CollectionsIcon,
  DatabaseIcon,
  DeleteIcon,
  DuplicateIcon,
  EditIcon,
  ExportIcon,
  FavoritedIcon,
  FavoriteIcon,
  FileTextIcon,
  FilterIcon,
  FolderIcon,
  FolderOffIcon,
  FolderOpenIcon,
  GlobeIcon,
  HomeIcon,
  InformationIcon,
  LinkIcon,
  LocateIcon,
  OpenInNewIcon,
  PageIcon,
  PresentationIcon,
  TableIcon,
  PlusIcon,
  PlusThickIcon,
  RemoveFolderIcon,
  SearchIcon,
  SortIcon,
  SplitViewIcon,
  TagIcon,
  TagsIcon,
} from "@myoxus/icons/react";
import {
  LiveData,
  useFramework,
  useLiveData,
  useServiceOptional,
  useServices,
} from "@myoxus/infra";
import {
  Badge,
  Box,
  Collapse,
  type DropTargetDropEvent,
  Group,
  IconButton,
  InlineLink,
  Menu,
  MenuItem,
  MenuPanel,
  MenuSeparator,
  MenuSub,
  MyoxusLoader,
  notify,
  SearchInput,
  SidebarNavSectionBody,
  SidebarNavSectionHeading,
  Stack,
  StructureTreeActionButton,
  StructureTreeColorIcon,
  StructureTreeEmptySection,
  StructureTreeEmptySectionAction,
  StructureTreeEmptySectionIcon,
  StructureTreeEmptySectionMessage,
  StructureTreeLoading,
  Tooltip,
  useConfirmModal,
  VisuallyHidden,
} from "@myoxus/ui-facade";
import {
  createContext,
  Fragment,
  memo,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";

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
  canDropOnSiblingNode,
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
import {
  computeTreeFilterVisibility,
  type OrganizeTreeSortMode,
  type SortableTreeChildMeta,
  sortOrganizeItems,
  type TreeFilterVisibility,
} from "./tree-sort";
import { fuzzyMatchText } from "@myoxus/core/utils/fuzzy-match";

const NOOP_COLLAPSE = () => {};
const EMPTY_TAG_IDS: string[] = [];
const EMPTY_HIGHLIGHTED_DOC_IDS: ReadonlySet<string> = new Set();
const FOLDERS_SECTION_EXPANDED_KEY = "sidebar:section:folders:expanded";
const FOLDERS_SORT_MODE_KEY = "sidebar:folders:sort";
const UNFILED_TREE_PATH = ["organize", "unfiled"];

const VALID_SORT_MODES: readonly OrganizeTreeSortMode[] = [
  "manual",
  "name-asc",
  "name-desc",
  "updated-desc",
  "created-desc",
];

function isValidSortMode(value: unknown): value is OrganizeTreeSortMode {
  return (
    typeof value === "string" &&
    (VALID_SORT_MODES as readonly string[]).includes(value)
  );
}

interface OrganizeTreeViewState {
  readonly sortMode: OrganizeTreeSortMode;
  readonly isFiltering: boolean;
  readonly filterVisibility: TreeFilterVisibility | null;
  readonly resolveNodeSortMeta: (node: FolderNode) => SortableTreeChildMeta;
  readonly isChildRenderable: (node: FolderNode) => boolean;
  readonly isDocRenderable: (docId: string) => boolean;
  readonly highlightedDocIds: ReadonlySet<string>;
  readonly activeImportFolderId: string | null;
  readonly canDropExternalFiles: boolean;
  readonly onDropExternalFiles: (
    folder: FolderNode,
    dropped: ExtractedDroppedFiles,
  ) => void;
}

const DEFAULT_TREE_VIEW_STATE: OrganizeTreeViewState = {
  sortMode: "manual",
  isFiltering: false,
  filterVisibility: null,
  resolveNodeSortMeta: (node) => ({
    id: node.id ?? "",
    isFolder: node.type$.value === "folder",
    name: node.name$.value || node.data$.value || "",
  }),
  isChildRenderable: () => true,
  isDocRenderable: () => true,
  highlightedDocIds: EMPTY_HIGHLIGHTED_DOC_IDS,
  activeImportFolderId: null,
  canDropExternalFiles: false,
  onDropExternalFiles: () => {},
};

const OrganizeTreeViewContext = createContext<OrganizeTreeViewState>(
  DEFAULT_TREE_VIEW_STATE,
);

const UnfiledSectionIcon: StructureTreeNodeIcon = ({ className }) => (
  <FolderOffIcon className={className} />
);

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

const resolveSiblingDropEffect: StructureTreeNodeDropEffect = ({
  source,
  treeInstruction,
}) => {
  const entity = source.data.entity;
  if (!entity) return undefined;
  if (
    treeInstruction?.type === "reorder-above" ||
    treeInstruction?.type === "reorder-below" ||
    treeInstruction?.type === "reparent"
  ) {
    return entity.type === "folder" ||
      source.data.from?.at === "structure-tree:organize:folder-node"
      ? "move"
      : "link";
  }
  return undefined;
};

const ACTION_ICONS: Record<TreeActionIconKey, () => React.ReactNode> = {
  page: () => <PageIcon />,
  workbook: () => <TableIcon />,
  textDoc: () => <FileTextIcon />,
  presentation: () => <PresentationIcon />,
  folder: () => <FolderIcon />,
  "open-tab": () => <OpenInNewIcon />,
  split: () => <SplitViewIcon />,
  info: () => <InformationIcon />,
  duplicate: () => <DuplicateIcon />,
  favorite: () => <FavoriteIcon />,
  favorited: () => <FavoritedIcon />,
  edit: () => <EditIcon />,
  "remove-folder": () => <RemoveFolderIcon />,
  archive: () => <ArchiveIcon />,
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
  canOrganize,
  isRootParent,
  onUnsupportedDrop,
  onReparent,
}: {
  node: FolderNode;
  parentFolder: FolderNode;
  nodeType: string;
  targetWorkspaceId: string;
  targetId: string;
  canOrganize: boolean;
  isRootParent: boolean;
  onUnsupportedDrop: () => void;
  onReparent?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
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

  const dndData = useMemo<MyoxusDNDData | undefined>(() => {
    if (!canOrganize) return undefined;
    if (
      nodeType !== "workspace" &&
      isCrossWorkspaceResourceKind(nodeType) &&
      node.id
    ) {
      return {
        draggable: {
          entity: { type: nodeType, id: targetId },
          from: { at: "structure-tree:organize:folder-node", nodeId: node.id },
        },
        dropTarget: { at: `structure-tree:${nodeType}` },
      };
    }
    return {
      draggable: {},
      dropTarget: { at: "structure-tree:organize:folder" },
    };
  }, [canOrganize, node.id, nodeType, targetId]);

  const operations = useMemo<NodeOperation[]>(
    () =>
      canOrganize
        ? [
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
          ]
        : [],
    [canOrganize, node, t],
  );

  return (
    <StructureTreeNode
      name={displayName}
      icon={Icon}
      collapsed
      collapsible={false}
      canAcceptChildDrop={false}
      reorderable={canOrganize}
      dndData={dndData}
      canDrop={(args) =>
        canOrganize &&
        canDropOnSiblingNode(parentFolder, args, { isRootParent })
      }
      dropEffect={resolveSiblingDropEffect}
      postfix={<LinkIcon aria-hidden="true" />}
      operations={operations}
      onClick={() => void handleOpen()}
      onDrop={(data) => {
        if (node.id && canOrganize) {
          applySiblingEdgeDrop(parentFolder, node.id, data, {
            isRootParent,
            onUnsupportedDrop,
            onReparent,
          });
        }
      }}
      data-testid={`structure-tree-cross-workspace-${node.id}`}
    />
  );
}

function LinkedSimpleDocRow({
  docId,
  parentPath,
  extraOperations,
}: {
  docId: string;
  parentPath: string[];
  extraOperations?: NodeOperation[];
}) {
  const { docsService, docDisplayMetaService, globalContextService } =
    useServices({
      DocsService,
      DocDisplayMetaService,
      GlobalContextService,
    });
  const docRecord = useLiveData(docsService.list.doc$(docId));
  const trashed = useLiveData(docRecord?.trash$);
  const docKind = useLiveData(docRecord?.docKind$);
  const title = useLiveData(docDisplayMetaService.title$(docId));
  const DocIcon = useLiveData(docDisplayMetaService.icon$(docId));
  const RenderedDocIcon = useMemo<StructureTreeNodeIcon>(
    () =>
      function LinkedDocTreeNodeIcon({ className }) {
        return <DocIcon className={className} />;
      },
    [DocIcon],
  );
  const active =
    useLiveData(globalContextService.globalContext.docId.$) === docId;

  if (!docRecord || trashed || (docKind !== undefined && docKind !== "content"))
    return null;

  return (
    <StructureTreeNode
      name={title}
      icon={RenderedDocIcon}
      to={`/${docId}`}
      active={active}
      collapsed
      collapsible={false}
      canAcceptChildDrop={false}
      reorderable={false}
      extractEmojiAsIcon
      hoverPreviewDocId={docId}
      operations={extraOperations}
      data-structure-path={[...parentPath, `doc-${docId}`].join("/")}
    />
  );
}

function OrganizeDocRow({
  docId,
  node,
  parentFolder,
  parentPath,
  canOrganize,
  isRootParent,
  onUnsupportedDrop,
  onReparent,
}: {
  docId: string;
  node: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
  canOrganize: boolean;
  isRootParent: boolean;
  onUnsupportedDrop: () => void;
  onReparent?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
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
  const workspaceService = useServiceOptional(WorkspaceService);
  const workspaceDialogService = useServiceOptional(WorkspaceDialogService);
  const tagService = useServiceOptional(TagService);
  const guardService = useServiceOptional(GuardService);
  const treeView = useContext(OrganizeTreeViewContext);
  const { openConfirmModal } = useConfirmModal();
  const docRecord = useLiveData(docsService.list.doc$(docId));
  const trashed = useLiveData(docRecord?.trash$);
  const docKind = useLiveData(docRecord?.docKind$);
  const confirmedEditorKind = useLiveData(docRecord?.confirmedEditorKind$);
  const canLinkChildDoc = confirmedEditorKind === "standard";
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
  const canUpdate = useGuard("Doc_Update", docId);
  const canTrash = useGuard("Doc_Trash", docId);
  const [renaming, setRenaming] = useState(false);

  const selectedTagIds =
    useLiveData(
      useMemo(
        () => (tagService ? tagService.tagList.tagIdsByPageId$(docId) : null),
        [docId, tagService],
      ),
    ) ?? EMPTY_TAG_IDS;
  const assignmentState = useLiveData(
    useMemo(
      () => (tagService ? tagService.tagList.assignmentState$(docId) : null),
      [docId, tagService],
    ),
  );

  const dndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: canOrganize
        ? {
            entity: { type: "doc", id: docId },
            from: node.id
              ? { at: "structure-tree:organize:folder-node", nodeId: node.id }
              : undefined,
          }
        : {},
      dropTarget: { at: "structure-tree:doc" },
    }),
    [canOrganize, docId, node.id],
  );

  const handleDuplicate = useCallback(async () => {
    try {
      const newPageId = await docsService.duplicate(docId);
      workbenchService.workbench.openDoc(newPageId);
    } catch {
      notify.error({
        title: t["com.myoxus.common.operation-failed"](),
      });
    }
  }, [docId, docsService, t, workbenchService]);

  const handleMoveToTrash = useCallback(async () => {
    try {
      const workspace = workspaceService?.workspace;
      if (workspace?.engine?.doc?.updateAndWaitForSaved) {
        await workspace.engine.doc.updateAndWaitForSaved(workspace.id, () => {
          docsService.moveManyToTrash([docId]);
        });
      } else {
        docRecord?.moveToTrash();
      }
      notify({ title: t["com.myoxus.toastMessage.movedTrash"]() });
    } catch (error) {
      notify.error(UserFriendlyError.fromAny(error));
    }
  }, [docId, docRecord, docsService, t, workspaceService]);

  const handleDrop = useCallback(
    async (data: DropTargetDropEvent<MyoxusDNDData>) => {
      if (data.source.data.externalFilesPresent) {
        if (
          !isRootParent &&
          treeView.canDropExternalFiles &&
          data.source.data.externalFiles
        ) {
          treeView.onDropExternalFiles(
            parentFolder,
            data.source.data.externalFiles,
          );
        }
        return;
      }
      if (data.treeInstruction?.type === "make-child") {
        if (!canLinkChildDoc) {
          return;
        }
        const entity = data.source.data.entity;
        if (entity?.type === "doc") {
          const allowed = guardService
            ? await guardService.can("Doc_Update", docId)
            : canUpdate;
          if (!allowed) {
            notify({ title: t["com.myoxus.no-permission"]() });
            return;
          }
          await docsService.addLinkedDoc(docId, entity.id);
        } else {
          notify({ title: t["com.myoxus.rootAppSidebar.doc.link-doc-only"]() });
        }
        return;
      }
      if (node.id && canOrganize) {
        applySiblingEdgeDrop(parentFolder, node.id, data, {
          isRootParent,
          onUnsupportedDrop,
          onReparent,
        });
      }
    },
    [
      canLinkChildDoc,
      canOrganize,
      canUpdate,
      docId,
      docsService,
      guardService,
      isRootParent,
      node.id,
      onReparent,
      onUnsupportedDrop,
      parentFolder,
      t,
      treeView,
    ],
  );

  const operations = useMemo<NodeOperation[]>(() => {
    const descriptor: TreeNodeDescriptor = {
      kind: "doc",
      id: docId,
      name: title,
      folderNode: node,
      inFolder: true,
      isFavorite: Boolean(isFavorite),
      canModify: canUpdate,
      canDelete: canTrash,
    };
    const items = resolveNodeActions(descriptor, {
      t,
      onOpenNewTab: () =>
        workbenchService.workbench.openDoc(docId, { at: "new-tab" }),
      onOpenSplitView: () =>
        workbenchService.workbench.openDoc(docId, { at: "beside" }),
      onPageInfo: workspaceDialogService
        ? () => workspaceDialogService.open("doc-info", { docId })
        : undefined,
      onDuplicate: () => void handleDuplicate(),
      onStartRename: canUpdate ? () => setRenaming(true) : undefined,
      onToggleFavorite: () => favoriteService.favoriteList.toggle("doc", docId),
      onRemoveFromFolder: canOrganize ? () => node.delete() : undefined,
      onDelete: () => {
        openConfirmModal({
          title: t["com.myoxus.moveToTrash.confirmModal.title"](),
          description: t["com.myoxus.moveToTrash.confirmModal.description"]({
            title: title || t["Untitled"](),
          }),
          confirmText: t["com.myoxus.moveToTrash.confirmModal.confirm"](),
          cancelText: t["com.myoxus.moveToTrash.confirmModal.cancel"](),
          confirmButtonOptions: { variant: "error" as const },
          onConfirm: () => handleMoveToTrash(),
        });
      },
    });
    const addTagsSubmenu = tagService ? (
      <MenuSub
        subContentOptions={{ panelWidth: "large" }}
        triggerOptions={{
          "data-testid": "structure-tree-doc-add-tags",
          disabled: !canUpdate,
          prefixIcon: <TagsIcon />,
        }}
        items={
          <WorkspaceTagsMenuEditor
            assignmentState={assignmentState ?? undefined}
            commit={(nextIds) => tagService.tagList.setPageTags(docId, nextIds)}
            selectedTags={selectedTagIds}
            tagMode="inline-tag"
          />
        }
      >
        {t["com.myoxus.rootAppSidebar.organize.folder.add-tags"]()}
      </MenuSub>
    ) : null;
    return [
      {
        index: 0,
        view: renderGroupedActionMenu(
          items,
          <>
            {addTagsSubmenu}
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
            />
          </>,
        ),
      },
    ];
  }, [
    assignmentState,
    canOrganize,
    canTrash,
    canUpdate,
    docId,
    favoriteService,
    handleDuplicate,
    handleMoveToTrash,
    isFavorite,
    node,
    openConfirmModal,
    selectedTagIds,
    t,
    tagService,
    title,
    workbenchService,
    workspaceDialogService,
  ]);

  if (!docRecord || trashed || (docKind !== undefined && docKind !== "content"))
    return null;

  return (
    <StructureTreeNode
      name={title}
      icon={RenderedDocIcon}
      to={`/${docId}`}
      active={active}
      highlighted={treeView.highlightedDocIds.has(docId)}
      collapsed
      collapsible={false}
      canAcceptChildDrop={canLinkChildDoc}
      reorderable={canOrganize}
      extractEmojiAsIcon
      hoverPreviewDocId={docId}
      renameable={canUpdate}
      renaming={renaming}
      setRenaming={setRenaming}
      onRename={(next) => void docsService.changeDocTitle(docId, next)}
      explorerIconConfig={{ where: "doc", id: docId }}
      dndData={dndData}
      canDrop={(args) => {
        if (args.source.data.externalFilesPresent) {
          return !isRootParent && treeView.canDropExternalFiles;
        }
        if (args.treeInstruction?.type === "make-child") {
          return canLinkChildDoc && args.source.data.entity?.type === "doc";
        }
        return (
          canOrganize &&
          canDropOnSiblingNode(parentFolder, args, { isRootParent })
        );
      }}
      dropEffect={(args) => {
        if (args.source.data.externalFilesPresent) {
          return !isRootParent && treeView.canDropExternalFiles
            ? "import"
            : undefined;
        }
        if (args.treeInstruction?.type === "make-child") {
          return canLinkChildDoc && args.source.data.entity?.type === "doc"
            ? "link"
            : undefined;
        }
        return resolveSiblingDropEffect(args);
      }}
      operations={operations}
      onDrop={(data) => void handleDrop(data)}
      data-testid={`structure-tree-doc-${docId}`}
      data-structure-path={[...parentPath, `doc-${docId}`].join("/")}
    />
  );
}

function OrganizeCollectionDocs({
  collection,
  parentPath,
}: {
  collection: Collection;
  parentPath: string[];
}) {
  const t = useI18n();
  const { collectionService } = useServices({ CollectionService });
  const docIds = useLiveData(
    useMemo(() => LiveData.from(collection.watch(), []), [collection]),
  );
  const allowList = useLiveData(collection.allowList$);
  const allowSet = useMemo(() => new Set(allowList), [allowList]);

  return (
    <>
      {docIds.map((docId) => (
        <LinkedSimpleDocRow
          key={docId}
          docId={docId}
          parentPath={parentPath}
          extraOperations={
            allowSet.has(docId)
              ? [
                  {
                    index: 90,
                    view: (
                      <MenuItem
                        prefixIcon={<FilterIcon />}
                        onSelect={() => {
                          collectionService.removeDocFromCollection(
                            collection.id,
                            docId,
                          );
                          notify({
                            title:
                              t["com.myoxus.collection.removePage.success"](),
                          });
                        }}
                      >
                        {t["Remove special filter"]()}
                      </MenuItem>
                    ),
                  },
                ]
              : undefined
          }
        />
      ))}
    </>
  );
}

function OrganizeCollectionRow({
  collectionId,
  node,
  parentFolder,
  parentPath,
  canOrganize,
  isRootParent,
  onUnsupportedDrop,
  onReparent,
}: {
  collectionId: string;
  node: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
  canOrganize: boolean;
  isRootParent: boolean;
  onUnsupportedDrop: () => void;
  onReparent?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
}) {
  const t = useI18n();
  const {
    collectionService,
    docsService,
    favoriteService,
    globalContextService,
    workbenchService,
    workspaceDialogService,
  } = useServices({
    CollectionService,
    DocsService,
    FavoriteService,
    GlobalContextService,
    WorkbenchService,
    WorkspaceDialogService,
  });
  const { openConfirmModal } = useConfirmModal();
  const collection = useLiveData(collectionService.collection$(collectionId));
  const treeView = useContext(OrganizeTreeViewContext);
  const collectionDocIds =
    useLiveData(
      useMemo(
        () => (collection ? LiveData.from(collection.watch(), []) : null),
        [collection],
      ),
    ) ?? [];
  const hasVisibleDocs = useMemo(
    () => collectionDocIds.some((id) => treeView.isDocRenderable(id)),
    [collectionDocIds, treeView],
  );
  const name = useLiveData(collection?.name$) ?? "";
  const isFavorite = useLiveData(
    favoriteService.favoriteList.isFavorite$("collection", collectionId),
  );
  const active =
    useLiveData(globalContextService.globalContext.collectionId.$) ===
    collectionId;
  const path = useMemo(
    () => [...parentPath, `collection-${collectionId}`],
    [collectionId, parentPath],
  );
  const [collapsed, setCollapsed] = useTreeCollapsed(path);
  const [renaming, setRenaming] = useState(false);

  const handleCreateNewDoc = useCallback(() => {
    openConfirmModal({
      title: t["com.myoxus.collection.add-doc.confirm.title"](),
      description: t["com.myoxus.collection.add-doc.confirm.description"](),
      confirmText: t["Confirm"](),
      cancelText: t["Cancel"](),
      onConfirm: () => {
        const newDoc = docsService.createDoc();
        collectionService.addDocToCollection(collectionId, newDoc.id);
        setCollapsed(false);
        workbenchService.workbench.openDoc(newDoc.id);
      },
    });
  }, [
    collectionId,
    collectionService,
    docsService,
    openConfirmModal,
    setCollapsed,
    t,
    workbenchService,
  ]);

  const dndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: canOrganize
        ? {
            entity: { type: "collection", id: collectionId },
            from: node.id
              ? { at: "structure-tree:organize:folder-node", nodeId: node.id }
              : undefined,
          }
        : {},
      dropTarget: { at: "structure-tree:collection" },
    }),
    [canOrganize, collectionId, node.id],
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
        onCreateDoc: handleCreateNewDoc,
        onOpenNewTab: () =>
          workbenchService.workbench.openCollection(collectionId, {
            at: "new-tab",
          }),
        onOpenSplitView: () =>
          workbenchService.workbench.openCollection(collectionId, {
            at: "beside",
          }),
        onStartRename: () => setRenaming(true),
        onEditCollection: () =>
          workspaceDialogService.open("collection-editor", { collectionId }),
        onToggleFavorite: () =>
          favoriteService.favoriteList.toggle("collection", collectionId),
        onRemoveFromFolder: canOrganize ? () => node.delete() : undefined,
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
    return [
      {
        index: -1,
        inline: true,
        view: (
          <StructureTreeActionButton
            data-testid="collection-add-doc-button"
            tooltip={t[
              "com.myoxus.rootAppSidebar.explorer.collection-add-tooltip"
            ]()}
            onClick={(ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              handleCreateNewDoc();
            }}
          >
            <PlusIcon />
          </StructureTreeActionButton>
        ),
      },
      { index: 0, view: renderGroupedActionMenu(items) },
    ];
  }, [
    canOrganize,
    collectionId,
    collectionService,
    favoriteService,
    handleCreateNewDoc,
    isFavorite,
    name,
    node,
    openConfirmModal,
    t,
    workbenchService,
    workspaceDialogService,
  ]);

  if (!collection) return null;

  const target = `/all?${new URLSearchParams({ collection: collectionId }).toString()}`;

  return (
    <StructureTreeNode
      name={name || t["Untitled"]()}
      icon={CollectionNodeIcon}
      to={target}
      active={active}
      collapsed={!hasVisibleDocs || collapsed}
      collapsible={hasVisibleDocs}
      setCollapsed={setCollapsed}
      canAcceptChildDrop
      reorderable={canOrganize}
      renameable
      renaming={renaming}
      setRenaming={setRenaming}
      onRename={(next) =>
        collectionService.updateCollection(collectionId, { name: next })
      }
      explorerIconConfig={{ where: "collection", id: collectionId }}
      childrenPlaceholder={t["com.myoxus.collection.emptyCollection"]()}
      dndData={dndData}
      canDrop={(args) => {
        if (args.treeInstruction?.type === "make-child") {
          return args.source.data.entity?.type === "doc";
        }
        return (
          canOrganize &&
          canDropOnSiblingNode(parentFolder, args, { isRootParent })
        );
      }}
      dropEffect={(args) => {
        if (args.treeInstruction?.type === "make-child") {
          return args.source.data.entity?.type === "doc" ? "link" : undefined;
        }
        return resolveSiblingDropEffect(args);
      }}
      operations={operations}
      onDrop={(data) => {
        if (data.treeInstruction?.type === "make-child") {
          const entity = data.source.data.entity;
          if (entity?.type === "doc") {
            if (collection.allowList$.value.includes(entity.id)) {
              notify({
                title: t["com.myoxus.collection.addPage.alreadyExists"](),
              });
            } else {
              collectionService.addDocToCollection(collectionId, entity.id);
              setCollapsed(false);
            }
          }
          return;
        }
        if (node.id && canOrganize) {
          applySiblingEdgeDrop(parentFolder, node.id, data, {
            isRootParent,
            onUnsupportedDrop,
            onReparent,
          });
        }
      }}
      data-testid={`structure-tree-collection-${collectionId}`}
      data-structure-path={path.join("/")}
    >
      {!collapsed ? (
        <OrganizeCollectionDocs collection={collection} parentPath={path} />
      ) : null}
    </StructureTreeNode>
  );
}

function OrganizeTagDocs({
  tag,
  parentPath,
}: {
  tag: Tag;
  parentPath: string[];
}) {
  const pageIds = useLiveData(tag.pageIds$);
  return (
    <>
      {pageIds.map((docId) => (
        <LinkedSimpleDocRow key={docId} docId={docId} parentPath={parentPath} />
      ))}
    </>
  );
}

function OrganizeTagRow({
  tagId,
  node,
  parentFolder,
  parentPath,
  canOrganize,
  isRootParent,
  onUnsupportedDrop,
  onReparent,
}: {
  tagId: string;
  node: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
  canOrganize: boolean;
  isRootParent: boolean;
  onUnsupportedDrop: () => void;
  onReparent?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
}) {
  const t = useI18n();
  const {
    docsService,
    favoriteService,
    globalContextService,
    tagService,
    workbenchService,
  } = useServices({
    DocsService,
    FavoriteService,
    GlobalContextService,
    TagService,
    WorkbenchService,
  });
  const tagCommands = useWorkspaceTagCommands();
  const tag = useLiveData(tagService.tagList.tagByTagId$(tagId));
  const treeView = useContext(OrganizeTreeViewContext);
  const tagPageIds = useLiveData(tag?.pageIds$) ?? [];
  const hasVisibleTagDocs = useMemo(
    () => tagPageIds.some((id) => treeView.isDocRenderable(id)),
    [tagPageIds, treeView],
  );
  const name = useLiveData(tag?.value$) ?? "";
  const color = useLiveData(tag?.color$);
  const tagArchived = useLiveData(tag?.archived$) ?? false;
  const catalogState = useLiveData(tagService.tagList.catalogState$);
  const writable = catalogState.status === "ready" && !tagArchived;
  const canDeleteTag = useGuard("Workspace_Properties_Delete");
  const isFavorite = useLiveData(
    favoriteService.favoriteList.isFavorite$("tag", tagId),
  );
  const active =
    useLiveData(globalContextService.globalContext.tagId.$) === tagId;
  const path = useMemo(
    () => [...parentPath, `tag-${tagId}`],
    [parentPath, tagId],
  );
  const [collapsed, setCollapsed] = useTreeCollapsed(path);
  const [renaming, setRenaming] = useState(false);

  const TagDotIcon = useMemo<StructureTreeNodeIcon>(
    () =>
      function TagNodeIcon() {
        return color ? <StructureTreeColorIcon color={color} /> : <TagIcon />;
      },
    [color],
  );

  const handleCreateDocInTag = useCallback(async () => {
    if (!writable || !tag) return;
    const newDoc = docsService.createDoc();
    try {
      await tag.tag(newDoc.id);
      setCollapsed(false);
    } catch (error) {
      tagCommands.reportError(error);
    }
    workbenchService.workbench.openDoc(newDoc.id);
  }, [docsService, setCollapsed, tag, tagCommands, workbenchService, writable]);

  const dndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: canOrganize
        ? {
            entity: { type: "tag", id: tagId },
            from: node.id
              ? { at: "structure-tree:organize:folder-node", nodeId: node.id }
              : undefined,
          }
        : {},
      dropTarget: { at: "structure-tree:tag" },
    }),
    [canOrganize, node.id, tagId],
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
        canModify: writable,
        canDelete: writable && canDeleteTag,
      },
      {
        t,
        onOpenNewTab: () =>
          workbenchService.workbench.openTag(tagId, { at: "new-tab" }),
        onOpenSplitView: () =>
          workbenchService.workbench.openTag(tagId, { at: "beside" }),
        onStartRename: writable ? () => setRenaming(true) : undefined,
        onToggleFavorite: () =>
          favoriteService.favoriteList.toggle("tag", tagId),
        onRemoveFromFolder: canOrganize ? () => node.delete() : undefined,
        onArchive:
          writable && canDeleteTag
            ? () => void tagCommands.archiveTags([tagId])
            : undefined,
      },
    );
    const list: NodeOperation[] = [];
    if (writable) {
      list.push({
        index: -1,
        inline: true,
        view: (
          <StructureTreeActionButton
            data-testid="tag-add-doc-button"
            tooltip={t["com.myoxus.rootAppSidebar.explorer.tag-add-tooltip"]()}
            onClick={(ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              void handleCreateDocInTag();
            }}
          >
            <PlusIcon />
          </StructureTreeActionButton>
        ),
      });
    }
    list.push({
      index: 0,
      view: renderGroupedActionMenu(
        items,
        <WorkspaceContentOperationMenuItems
          selection={{
            type: "resources",
            resources: [
              { id: tagId, kind: WorkspaceContentResourceKindType.Tag },
            ],
          }}
        />,
      ),
    });
    return list;
  }, [
    canDeleteTag,
    canOrganize,
    favoriteService,
    handleCreateDocInTag,
    isFavorite,
    name,
    node,
    t,
    tagCommands,
    tagId,
    workbenchService,
    writable,
  ]);

  if (!tag) return null;

  return (
    <StructureTreeNode
      name={name || t["Untitled"]()}
      icon={TagDotIcon}
      to={`/tag/${tagId}`}
      active={active}
      collapsed={!hasVisibleTagDocs || collapsed}
      collapsible={hasVisibleTagDocs}
      setCollapsed={setCollapsed}
      canAcceptChildDrop={writable}
      reorderable={canOrganize}
      renameable={writable}
      renaming={renaming}
      setRenaming={setRenaming}
      onRename={(next) => void tagCommands.renameTag(tagId, next)}
      explorerIconConfig={{ where: "tag", id: tagId }}
      childrenPlaceholder={t["com.myoxus.rootAppSidebar.tags.no-doc"]()}
      dndData={dndData}
      canDrop={(args) => {
        if (args.treeInstruction?.type === "make-child") {
          return writable && args.source.data.entity?.type === "doc";
        }
        return (
          canOrganize &&
          canDropOnSiblingNode(parentFolder, args, { isRootParent })
        );
      }}
      dropEffect={(args) => {
        if (args.treeInstruction?.type === "make-child") {
          return writable && args.source.data.entity?.type === "doc"
            ? "link"
            : undefined;
        }
        return resolveSiblingDropEffect(args);
      }}
      operations={operations}
      onDrop={(data) => {
        if (data.treeInstruction?.type === "make-child") {
          const entity = data.source.data.entity;
          if (entity?.type === "doc") {
            if (!writable) return;
            void tag
              .tag(entity.id)
              .then(() => setCollapsed(false))
              .catch((err) => tagCommands.reportError(err));
          } else {
            notify({ title: t["com.myoxus.rootAppSidebar.tag.doc-only"]() });
          }
          return;
        }
        if (node.id && canOrganize) {
          applySiblingEdgeDrop(parentFolder, node.id, data, {
            isRootParent,
            onUnsupportedDrop,
            onReparent,
          });
        }
      }}
      data-testid={`structure-tree-tag-${tagId}`}
      data-structure-path={path.join("/")}
    >
      {!collapsed ? <OrganizeTagDocs tag={tag} parentPath={path} /> : null}
    </StructureTreeNode>
  );
}

const OrganizeFolderBranch = memo(function OrganizeFolderBranch({
  folder,
  parentFolder,
  parentPath,
  initialRenamingId,
  onClearInitialRenaming,
  canOrganize,
  isRootParent,
  onUnsupportedDrop,
  onReparent,
}: {
  folder: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
  initialRenamingId: string | null;
  onClearInitialRenaming: () => void;
  canOrganize: boolean;
  isRootParent: boolean;
  onUnsupportedDrop: () => void;
  onReparent?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
}) {
  const t = useI18n();
  const { favoriteService } = useServices({ FavoriteService });
  const docsService = useServiceOptional(DocsService);
  const workbenchService = useServiceOptional(WorkbenchService);
  const workspaceDialogService = useServiceOptional(WorkspaceDialogService);
  const workspaceService = useServiceOptional(WorkspaceService);
  const workspaceServerService = useServiceOptional(WorkspaceServerService);
  const server = useLiveData(workspaceServerService?.server$);
  const account = useLiveData(server?.account$);
  const canCreateDoc = useGuard("Workspace_CreateDoc");
  const isCloudWorkspace = Boolean(
    workspaceService?.workspace &&
    workspaceService.workspace.flavour !== "local",
  );
  const { mutate } = useSWRConfig();
  const createPageInFolder = useCreatePageInFolder();
  const folderId = folder.id ?? "";
  const { create: createTextDoc } = useCreateTextDoc(folderId);
  const { create: createWorkbook } = useCreateWorkbook(folderId);
  const { create: createPresentation } = useCreatePresentation({ folder });
  const path = useMemo(
    () => [...parentPath, `folder-${folderId}`],
    [folderId, parentPath],
  );
  const [collapsed, setCollapsed] = useTreeCollapsed(path);
  const treeView = useContext(OrganizeTreeViewContext);
  const name = useLiveData(folder.name$) || t["Untitled"]();
  const rawChildren = useLiveData(folder.sortedChildren$);
  const children = useMemo(
    () =>
      sortOrganizeItems(
        rawChildren,
        treeView.sortMode,
        treeView.resolveNodeSortMeta,
      ),
    [rawChildren, treeView.resolveNodeSortMeta, treeView.sortMode],
  );
  const activeLocation = useLiveData(workbenchService?.workbench?.location$);
  const active =
    activeLocation?.pathname === "/overview" &&
    new URLSearchParams(activeLocation.search).get("folder") === folderId;
  const isFavorite = useLiveData(
    favoriteService.favoriteList.isFavorite$("folder", folderId),
  );
  const [renaming, setRenaming] = useState(false);
  const [newSubfolderId, setNewSubfolderId] = useState<string | null>(null);
  const clearNewSubfolderId = useCallback(() => setNewSubfolderId(null), []);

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
      if (!workspaceDialogService || !canOrganize) return;
      const existingIds = children
        .filter((child) => child.type$.value === kind)
        .map((child) => child.data$.value)
        .filter((id): id is string => {
          if (!id) return false;
          if (
            kind === "doc" &&
            docsService &&
            typeof docsService.resolveDocKind === "function"
          ) {
            return docsService.resolveDocKind(id) === "content";
          }
          return true;
        });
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
              prevSet.has(childId) &&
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
    [
      canOrganize,
      children,
      docsService,
      folder,
      setCollapsed,
      workspaceDialogService,
    ],
  );

  const dndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: canOrganize
        ? {
            entity: { type: "folder", id: folderId },
            from: {
              at: "structure-tree:organize:folder-node",
              nodeId: folderId,
            },
          }
        : {},
      dropTarget: { at: "structure-tree:organize:folder" },
    }),
    [canOrganize, folderId],
  );

  const resolveFolderDropEffect = useCallback<StructureTreeNodeDropEffect>(
    ({ source, treeInstruction }) => {
      if (source.data.externalFilesPresent) {
        return treeView.canDropExternalFiles ? "import" : undefined;
      }
      const entity = source.data.entity;
      if (!entity) return undefined;
      if (
        treeInstruction?.type === "reorder-above" ||
        treeInstruction?.type === "reorder-below" ||
        treeInstruction?.type === "reparent"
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
    [folder, treeView.canDropExternalFiles],
  );

  const handleFolderDrop = useCallback(
    (data: DropTargetDropEvent<MyoxusDNDData>) => {
      if (data.source.data.externalFilesPresent) {
        if (treeView.canDropExternalFiles && data.source.data.externalFiles) {
          setCollapsed(false);
          treeView.onDropExternalFiles(folder, data.source.data.externalFiles);
        }
        return;
      }
      if (!canOrganize) return;
      applyFolderDrop(folder, data, {
        parentFolder,
        isRootParent,
        onExpand: () => setCollapsed(false),
        onUnsupportedDrop,
        onReparent,
      });
    },
    [
      canOrganize,
      folder,
      isRootParent,
      onReparent,
      onUnsupportedDrop,
      parentFolder,
      setCollapsed,
      treeView,
    ],
  );

  const operations = useMemo<NodeOperation[]>(() => {
    const items = resolveNodeActions(
      {
        kind: "folder",
        id: folderId,
        name,
        folderNode: folder,
        isFavorite: Boolean(isFavorite),
        canModify: canOrganize,
        canDelete: canOrganize,
      },
      {
        t,
        onCreateDoc: canOrganize
          ? () => {
              setCollapsed(false);
              createPageInFolder(folder);
            }
          : undefined,
        onCreateTextDoc:
          canOrganize && Boolean(folderId) && createTextDoc
            ? () => {
                setCollapsed(false);
                void createTextDoc();
              }
            : undefined,
        onCreateWorkbook:
          canOrganize && createWorkbook
            ? () => {
                setCollapsed(false);
                void createWorkbook();
              }
            : undefined,
        onCreatePresentation:
          canOrganize && createPresentation
            ? () => {
                setCollapsed(false);
                void createPresentation();
              }
            : undefined,
        onCreateSubfolder: canOrganize
          ? () => {
              setCollapsed(false);
              const created = folder.createFolder(
                t["com.myoxus.rootAppSidebar.organize.new-folders"](),
                folder.indexAt("before"),
              );
              if (typeof created === "string") setNewSubfolderId(created);
            }
          : undefined,
        onAddDocs:
          canOrganize && workspaceDialogService
            ? () => handleSyncFolderLinks("doc")
            : undefined,
        onStartRename: canOrganize ? () => setRenaming(true) : undefined,
        onToggleFavorite: () =>
          favoriteService.favoriteList.toggle("folder", folderId),
        onDelete: canOrganize
          ? () => {
              const notifyDeleted = () => {
                notify({
                  title: t[
                    "com.myoxus.rootAppSidebar.organize.delete.notify-title"
                  ]({
                    name,
                  }),
                  message:
                    t[
                      "com.myoxus.rootAppSidebar.organize.delete.notify-message"
                    ](),
                });
              };
              const workspace = workspaceService?.workspace;
              const isLocal = !workspace || workspace.flavour === "local";
              if (isLocal) {
                const boundOverviewIds =
                  folder.store.subtreeOverviewDocIds(folderId);
                folder.delete();
                if (boundOverviewIds.length > 0 && docsService) {
                  docsService.deleteLocalOverviewDocs(boundOverviewIds);
                }
                if (active) {
                  workbenchService?.workbench.open("/overview", {
                    at: "active",
                  });
                }
                notifyDeleted();
                return;
              }
              if (navigator.onLine && server) {
                void server
                  .gql({
                    query: deleteFolderMutation,
                    variables: { workspaceId: workspace.id, folderId },
                  })
                  .then(async (result) => {
                    if (account) {
                      await mutate<WorkspaceOverviewSettingsQuery>(
                        [
                          workspaceOverviewSettingsQuery.id,
                          server.id,
                          server.baseUrl,
                          account.id,
                          workspace.id,
                        ],
                        (cached) =>
                          cached?.workspace?.overviewSettings
                            ? {
                                workspace: {
                                  ...cached.workspace,
                                  overviewSettings: {
                                    ...cached.workspace.overviewSettings,
                                    revision:
                                      result.deleteFolder.overviewRevision,
                                  },
                                },
                              }
                            : cached,
                        { revalidate: false },
                      );
                    }
                    if (active) {
                      workbenchService?.workbench.open("/overview", {
                        at: "active",
                      });
                    }
                    notifyDeleted();
                  })
                  .catch(() => {
                    notify.error({
                      title: t["com.myoxus.common.operation-failed"](),
                    });
                  });
                return;
              }
              // Cloud-Offline: tombstone locally; server OverviewReconcilerService
              // cascades soft-deletion onto bound overviews upon CRDT sync.
              folder.delete();
              if (active) {
                workbenchService?.workbench.open("/overview", {
                  at: "active",
                });
              }
              notifyDeleted();
            }
          : undefined,
      },
    );
    const addOthersMenu =
      canOrganize && workspaceDialogService ? (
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
                {t[
                  "com.myoxus.rootAppSidebar.organize.folder.add-collections"
                ]()}
              </MenuItem>
            </>
          }
        >
          {t["com.myoxus.rootAppSidebar.organize.folder.add-others"]()}
        </MenuSub>
      ) : null;
    const hasFolderTransferActions =
      (isCloudWorkspace && Boolean(workspaceDialogService)) ||
      (canOrganize && canCreateDoc);
    return [
      {
        index: 0,
        view: renderGroupedActionMenu(
          items,
          hasFolderTransferActions ? (
            <>
              {isCloudWorkspace && workspaceDialogService ? (
                <MenuItem
                  data-testid={`organize-folder-export-okf-${folderId}`}
                  prefixIcon={<ExportIcon />}
                  disabled={!server}
                  onSelect={() =>
                    workspaceDialogService.open("okf-bundle-export", {
                      folderId,
                    })
                  }
                >
                  {t["com.myoxus.okf-bundle.export.action"]()}
                </MenuItem>
              ) : null}
              {canOrganize && canCreateDoc ? (
                <Import
                  targetFolderId={folderId}
                  onComplete={(result) => {
                    setCollapsed(false);
                    if (result.entryId) {
                      workbenchService?.workbench.openDoc(result.entryId);
                    } else if (result.docIds.length === 1) {
                      workbenchService?.workbench.openDoc(
                        result.pptx
                          ? { docId: result.docIds[0], mode: "edgeless" }
                          : result.docIds[0],
                      );
                    }
                  }}
                />
              ) : null}
              <WorkspaceContentOperationMenuItems
                selection={{ type: "folder", folderId, label: name }}
              />
            </>
          ) : isCloudWorkspace ? (
            <WorkspaceContentOperationMenuItems
              withSeparator={false}
              selection={{ type: "folder", folderId, label: name }}
            />
          ) : undefined,
          addOthersMenu,
        ),
      },
    ];
  }, [
    account,
    active,
    canCreateDoc,
    canOrganize,
    createPageInFolder,
    createPresentation,
    createTextDoc,
    createWorkbook,
    docsService,
    favoriteService,
    folder,
    folderId,
    handleSyncFolderLinks,
    isCloudWorkspace,
    isFavorite,
    mutate,
    name,
    server,
    setCollapsed,
    t,
    workbenchService,
    workspaceDialogService,
    workspaceService,
  ]);

  const visibleChildren = useMemo(
    () => children.filter((child) => treeView.isChildRenderable(child)),
    [children, treeView],
  );
  const hasChildren = visibleChildren.length > 0;
  const folderOverviewTo = `/overview?${new URLSearchParams({ folder: folderId })}`;
  const effectiveCollapsed =
    !hasChildren || (!treeView.isFiltering && collapsed);

  if (
    treeView.isFiltering &&
    treeView.filterVisibility &&
    folderId &&
    !treeView.filterVisibility.visibleFolderIds.has(folderId)
  ) {
    return null;
  }

  return (
    <StructureTreeNode
      name={name}
      icon={FolderClosedIcon}
      to={folderOverviewTo}
      active={active}
      collapsed={effectiveCollapsed}
      collapsible={hasChildren}
      canAcceptChildDrop={canOrganize}
      reorderable={canOrganize}
      setCollapsed={handleSetCollapsed}
      extractEmojiAsIcon
      renameable={canOrganize}
      renaming={renaming}
      setRenaming={handleSetRenaming}
      onRename={(next) => {
        const trimmed = next.trim();
        if (trimmed) folder.rename(trimmed);
      }}
      explorerIconConfig={{ where: "folder", id: folderId }}
      dndData={dndData}
      canDrop={(args) => {
        if (args.source.data.externalFilesPresent) {
          return treeView.canDropExternalFiles;
        }
        return (
          canOrganize && canDropOnFolderNode(folder, args, { isRootParent })
        );
      }}
      dropEffect={resolveFolderDropEffect}
      onDrop={handleFolderDrop}
      postfix={
        treeView.activeImportFolderId === folderId ? (
          <MyoxusLoader size="xs" />
        ) : undefined
      }
      operations={operations}
      data-testid={`structure-tree-folder-${folderId}`}
      data-structure-path={path.join("/")}
    >
      {visibleChildren.map((child) => (
        <OrganizeChildDispatcher
          key={child.id ?? "root-child"}
          node={child}
          parentFolder={folder}
          parentPath={path}
          canOrganize={canOrganize}
          isRootParent={false}
          onUnsupportedDrop={onUnsupportedDrop}
          onReparent={handleFolderDrop}
          initialRenamingId={newSubfolderId}
          onClearInitialRenaming={clearNewSubfolderId}
        />
      ))}
    </StructureTreeNode>
  );
});

const OrganizeChildDispatcher = memo(function OrganizeChildDispatcher({
  node,
  parentFolder,
  parentPath,
  canOrganize,
  isRootParent,
  onUnsupportedDrop,
  onReparent,
  initialRenamingId,
  onClearInitialRenaming,
}: {
  node: FolderNode;
  parentFolder: FolderNode;
  parentPath: string[];
  canOrganize: boolean;
  isRootParent: boolean;
  onUnsupportedDrop: () => void;
  onReparent?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
  initialRenamingId: string | null;
  onClearInitialRenaming: () => void;
}) {
  const type = useLiveData(node.type$);
  const dataId = useLiveData(node.data$);
  const targetWorkspaceId = useLiveData(node.targetWorkspaceId$);
  const treeView = useContext(OrganizeTreeViewContext);
  const t = useI18n();

  if (
    type !== "folder" &&
    treeView.isFiltering &&
    treeView.filterVisibility &&
    node.id &&
    !treeView.filterVisibility.matchedNodeIds.has(node.id)
  ) {
    return null;
  }

  if (type === "folder") {
    return (
      <OrganizeFolderBranch
        folder={node}
        parentFolder={parentFolder}
        parentPath={parentPath}
        canOrganize={canOrganize}
        isRootParent={isRootParent}
        onUnsupportedDrop={onUnsupportedDrop}
        onReparent={onReparent}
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
        reorderable={canOrganize}
        dndData={
          canOrganize
            ? {
                draggable: {},
                dropTarget: { at: "structure-tree:organize:folder" },
              }
            : undefined
        }
        canDrop={(args) =>
          canOrganize &&
          canDropOnSiblingNode(parentFolder, args, { isRootParent })
        }
        dropEffect={resolveSiblingDropEffect}
        onDrop={(data) => {
          if (node.id && canOrganize) {
            applySiblingEdgeDrop(parentFolder, node.id, data, {
              isRootParent,
              onUnsupportedDrop,
              onReparent,
            });
          }
        }}
        operations={
          canOrganize
            ? [
                {
                  index: 100,
                  view: (
                    <MenuItem
                      type="danger"
                      prefixIcon={<RemoveFolderIcon />}
                      onSelect={() => node.delete()}
                    >
                      {t[
                        "com.myoxus.rootAppSidebar.organize.delete-from-folder"
                      ]()}
                    </MenuItem>
                  ),
                },
              ]
            : undefined
        }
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
        canOrganize={canOrganize}
        isRootParent={isRootParent}
        onUnsupportedDrop={onUnsupportedDrop}
        onReparent={onReparent}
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
        canOrganize={canOrganize}
        isRootParent={isRootParent}
        onUnsupportedDrop={onUnsupportedDrop}
        onReparent={onReparent}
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
        canOrganize={canOrganize}
        isRootParent={isRootParent}
        onUnsupportedDrop={onUnsupportedDrop}
        onReparent={onReparent}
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
        canOrganize={canOrganize}
        isRootParent={isRootParent}
        onUnsupportedDrop={onUnsupportedDrop}
        onReparent={onReparent}
      />
    );
  }

  if (type === "database") {
    return (
      <StructureTreeDatabaseNode
        databaseId={dataId}
        parentPath={parentPath}
        reorderable={canOrganize}
        location={
          node.id
            ? { at: "structure-tree:organize:folder-node", nodeId: node.id }
            : undefined
        }
        canDrop={(args) =>
          canOrganize &&
          canDropOnSiblingNode(parentFolder, args, { isRootParent })
        }
        dropEffect={resolveSiblingDropEffect}
        onDrop={(data) => {
          if (node.id && canOrganize) {
            applySiblingEdgeDrop(parentFolder, node.id, data, {
              isRootParent,
              onUnsupportedDrop,
              onReparent,
            });
          }
        }}
        operations={
          canOrganize
            ? [
                {
                  index: 100,
                  view: (
                    <MenuItem
                      type="danger"
                      prefixIcon={<RemoveFolderIcon />}
                      onSelect={() => node.delete()}
                    >
                      {t[
                        "com.myoxus.rootAppSidebar.organize.delete-from-folder"
                      ]()}
                    </MenuItem>
                  ),
                },
              ]
            : undefined
        }
      />
    );
  }

  return null;
});

const ORGANIZE_ROOT_PATH = ["organize"];

function UnfiledDocRow({ docId }: { docId: string }) {
  const t = useI18n();
  const {
    docsService,
    docDisplayMetaService,
    favoriteService,
    globalContextService,
  } = useServices({
    DocsService,
    DocDisplayMetaService,
    FavoriteService,
    GlobalContextService,
  });
  const workbenchService = useServiceOptional(WorkbenchService);
  const docRecord = useLiveData(docsService.list.doc$(docId));
  const trashed = useLiveData(docRecord?.trash$);
  const docKind = useLiveData(docRecord?.docKind$);
  const isTemplate = useLiveData(docRecord?.isTemplate$);
  const title = useLiveData(docDisplayMetaService.title$(docId));
  const DocIcon = useLiveData(docDisplayMetaService.icon$(docId));
  const isFavorite = useLiveData(
    favoriteService.favoriteList.isFavorite$("doc", docId),
  );
  const active =
    useLiveData(globalContextService.globalContext.docId.$) === docId;
  const canTrash = useGuard("Doc_Trash", docId);

  const RenderedDocIcon = useMemo<StructureTreeNodeIcon>(
    () =>
      function UnfiledDocTreeIcon({ className }) {
        return <DocIcon className={className} />;
      },
    [DocIcon],
  );

  const dndData = useMemo<MyoxusDNDData>(
    () => ({
      draggable: {
        entity: { type: "doc", id: docId },
        from: { at: "structure-tree:unfiled:list" },
      },
      dropTarget: { at: "structure-tree:doc" },
    }),
    [docId],
  );

  const operations = useMemo<NodeOperation[]>(() => {
    const items = (
      <>
        {workbenchService ? (
          <MenuItem
            prefixIcon={<SplitViewIcon />}
            onSelect={() =>
              workbenchService.workbench.openDoc(docId, { at: "beside" })
            }
          >
            {t["com.myoxus.workbench.split-view.page-menu-open"]()}
          </MenuItem>
        ) : null}
        <MenuItem
          prefixIcon={isFavorite ? <FavoritedIcon /> : <FavoriteIcon />}
          onSelect={() => favoriteService.favoriteList.toggle("doc", docId)}
        >
          {isFavorite
            ? t["com.myoxus.favoritePageOperation.remove"]()
            : t["com.myoxus.favoritePageOperation.add"]()}
        </MenuItem>
        {canTrash && docRecord ? (
          <>
            <MenuSeparator />
            <MenuItem
              type="danger"
              prefixIcon={<DeleteIcon />}
              onSelect={() => docRecord.moveToTrash()}
            >
              {t["com.myoxus.moveToTrash.title"]()}
            </MenuItem>
          </>
        ) : null}
      </>
    );
    return [{ index: 0, view: items }];
  }, [
    canTrash,
    docId,
    docRecord,
    favoriteService,
    isFavorite,
    t,
    workbenchService,
  ]);

  if (
    !docRecord ||
    trashed ||
    (docKind !== undefined ? docKind !== "content" : isTemplate)
  )
    return null;

  return (
    <StructureTreeNode
      name={title}
      icon={RenderedDocIcon}
      to={`/${docId}`}
      active={active}
      collapsed
      collapsible={false}
      reorderable={false}
      canAcceptChildDrop={false}
      dndData={dndData}
      hoverPreviewDocId={docId}
      operations={operations}
      data-testid={`structure-tree-doc-${docId}`}
    />
  );
}

function UnfiledDocsBranch({
  filterQuery,
  linkedDocIds,
  sortMode,
}: {
  filterQuery: string;
  linkedDocIds: ReadonlySet<string>;
  sortMode: OrganizeTreeSortMode;
}) {
  const t = useI18n();
  const docsService = useServiceOptional(DocsService);
  const journalService = useServiceOptional(JournalService);
  const [collapsed, setCollapsed] = useTreeCollapsed(UNFILED_TREE_PATH);
  const docs = useLiveData(docsService?.list.docs$);
  const trashDocs = useLiveData(docsService?.list.trashDocs$);
  const trashDocIds = useMemo(
    () => (trashDocs ? new Set(trashDocs.map((doc) => doc.id)) : null),
    [trashDocs],
  );
  const docKinds$ = useMemo(
    () =>
      docsService && typeof docsService.docKinds$ === "function"
        ? LiveData.from<ReadonlyMap<string, string> | undefined>(
            docsService.docKinds$(),
            undefined,
          )
        : undefined,
    [docsService],
  );
  const docKinds = useLiveData(docKinds$);
  const templateStates$ = useMemo(
    () =>
      !docKinds$ &&
      docsService &&
      typeof docsService.propertyValues$ === "function"
        ? LiveData.from<ReadonlyMap<string, string | undefined> | undefined>(
            docsService.propertyValues$("isTemplate"),
            undefined,
          )
        : undefined,
    [docKinds$, docsService],
  );
  const templateStates = useLiveData(templateStates$);
  const journalDates$ = useMemo(
    () =>
      docsService && typeof docsService.propertyValues$ === "function"
        ? LiveData.from<ReadonlyMap<string, string | undefined> | undefined>(
            docsService.propertyValues$("journal"),
            undefined,
          )
        : undefined,
    [docsService],
  );
  const journalDates = useLiveData(journalDates$);

  const unfiledDocs = useMemo(() => {
    if (!docs) return [];
    // Wait for resolved document kind / journal metadata so templates, guides,
    // overviews, database rows, unclassified remote arrivals, and journals
    // never flash into the unfiled section during initial cloud hydration.
    if (docKinds$ && docKinds === undefined) return [];
    if (templateStates$ && templateStates === undefined) return [];
    if (journalDates$ && journalDates === undefined) return [];
    const trimmedFilter = filterQuery.trim();
    const candidates = docs.filter((doc) => {
      if (trashDocIds ? trashDocIds.has(doc.id) : doc.trash$.value)
        return false;
      if (linkedDocIds.has(doc.id)) return false;
      if (docKinds) {
        if (docKinds.get(doc.id) !== "content") return false;
      } else if (
        templateStates?.get(doc.id) === "true" ||
        doc.isTemplate$?.value === true
      ) {
        return false;
      }
      if (
        journalDates
          ? Boolean(journalDates.get(doc.id))
          : Boolean(
              typeof journalService?.getJournalDate === "function"
                ? journalService.getJournalDate(doc.id)
                : journalService?.journalDate$(doc.id).value,
            )
      ) {
        return false;
      }
      if (trimmedFilter) {
        const title = doc.title$.value || t["Untitled"]();
        if (!fuzzyMatchText(title, trimmedFilter).matched) return false;
      }
      return true;
    });
    return sortOrganizeItems(candidates, sortMode, (doc) => ({
      id: doc.id,
      isFolder: false,
      name: doc.title$.value || t["Untitled"](),
      updatedAt: doc.meta$.value.updatedDate ?? doc.meta$.value.createDate ?? 0,
      createdAt: doc.meta$.value.createDate ?? 0,
    }));
  }, [
    docKinds,
    docKinds$,
    docs,
    filterQuery,
    journalDates,
    journalDates$,
    journalService,
    linkedDocIds,
    sortMode,
    t,
    templateStates,
    templateStates$,
    trashDocIds,
  ]);

  if (unfiledDocs.length === 0) return null;

  const effectiveCollapsed = filterQuery.trim() ? false : collapsed;

  return (
    <StructureTreeNode
      name={t["com.myoxus.sidebar.hierarchy.unfiled"]()}
      icon={UnfiledSectionIcon}
      collapsed={effectiveCollapsed}
      collapsible
      setCollapsed={setCollapsed}
      postfix={<Badge tone="neutral">{unfiledDocs.length}</Badge>}
      data-testid="structure-tree-unfiled-group"
    >
      {unfiledDocs.map((doc) => (
        <UnfiledDocRow key={doc.id} docId={doc.id} />
      ))}
    </StructureTreeNode>
  );
}

/**
 * Workspace folder hierarchy section rendered in the persistent left sidebar.
 * Hosts the Workspace Home root row, independent public-workspace badge link,
 * folder creation, recursive data-driven folder branches, sorting, quick filter,
 * active-doc reveal, collapse-all, and unfiled workspace documents.
 */
export function StructureTreeOrganizeTree({
  chrome = "folders",
  currentDocId,
  expanded: controlledExpanded,
  onExpandedChange,
}: {
  chrome?: "folders" | "organize" | "section" | "plain";
  currentDocId?: string;
  expanded?: boolean;
  onExpandedChange?: (expanded: boolean) => void;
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
  const docsService = useServiceOptional(DocsService);
  const collectionService = useServiceOptional(CollectionService);
  const tagService = useServiceOptional(TagService);
  const globalContextService = useServiceOptional(GlobalContextService);
  const activeDocId =
    useLiveData(globalContextService?.globalContext.docId.$) ?? undefined;
  const resolvedDocId = currentDocId ?? activeDocId;
  const navigate = useNavigateHelper();
  const folderTree = organizeService.folderTree;
  const rootFolder = folderTree.rootFolder;
  const [createdFolderId, setCreatedFolderId] = useState<string | null>(null);
  const clearCreatedFolderId = useCallback(() => setCreatedFolderId(null), []);
  const [filterOpen, setFilterOpen] = useState(false);
  const [filterQuery, setFilterQuery] = useState("");
  const isLoading = useLiveData(folderTree.isLoading$);
  const rawRootChildren = useLiveData(rootFolder.sortedChildren$);
  const linkedDocIds = useLiveData(folderTree.linkedDocIds$);
  const allFolderRows = useLiveData(
    filterQuery.trim() ? folderTree.allFolderRows$ : undefined,
  );
  const allDocs = useLiveData(docsService?.list.docs$);
  const trashDocs = useLiveData(docsService?.list.trashDocs$);
  const docKinds$ = useMemo(
    () =>
      docsService && typeof docsService.docKinds$ === "function"
        ? LiveData.from<ReadonlyMap<string, string> | undefined>(
            docsService.docKinds$(),
            undefined,
          )
        : undefined,
    [docsService],
  );
  const docKinds = useLiveData(docKinds$);
  const allCollections = useLiveData(collectionService?.collectionMetas$);
  const allTags = useLiveData(tagService?.tagList.tagMetas$);

  const framework = useFramework();
  const globalState = useMemo(
    () => framework.getOptional(GlobalState) ?? null,
    [framework],
  );
  const isControlledExpanded = controlledExpanded !== undefined;
  const [uncontrolledSectionExpanded, setUncontrolledSectionExpanded] =
    useState(
      () => globalState?.get<boolean>(FOLDERS_SECTION_EXPANDED_KEY) ?? true,
    );
  const sectionExpanded = isControlledExpanded
    ? controlledExpanded
    : uncontrolledSectionExpanded;
  const [sortMode, setSortMode] = useState<OrganizeTreeSortMode>(() => {
    const stored = globalState?.get<string>(FOLDERS_SORT_MODE_KEY);
    return isValidSortMode(stored) ? stored : "manual";
  });

  useEffect(() => {
    if (!globalState) return;
    const expandedSub = isControlledExpanded
      ? null
      : globalState
          .watch<boolean>(FOLDERS_SECTION_EXPANDED_KEY)
          .subscribe((value) => {
            setUncontrolledSectionExpanded(value ?? true);
          });
    const sortSub = globalState
      .watch<string>(FOLDERS_SORT_MODE_KEY)
      .subscribe((value) => {
        if (isValidSortMode(value)) setSortMode(value);
      });
    return () => {
      expandedSub?.unsubscribe();
      sortSub.unsubscribe();
    };
  }, [globalState, isControlledExpanded]);

  const setSectionExpanded = useCallback(
    (next: boolean) => {
      if (onExpandedChange) {
        onExpandedChange(next);
        return;
      }
      setUncontrolledSectionExpanded(next);
      globalState?.set(FOLDERS_SECTION_EXPANDED_KEY, next);
    },
    [globalState, onExpandedChange],
  );

  const toggleSectionExpanded = useCallback(() => {
    setSectionExpanded(!sectionExpanded);
  }, [sectionExpanded, setSectionExpanded]);

  const handleSortModeChange = useCallback(
    (next: OrganizeTreeSortMode) => {
      setSortMode(next);
      globalState?.set(FOLDERS_SORT_MODE_KEY, next);
    },
    [globalState],
  );

  const docsById = useMemo(
    () => new Map((allDocs ?? []).map((doc) => [doc.id, doc])),
    [allDocs],
  );
  const collectionsById = useMemo(
    () => new Map((allCollections ?? []).map((c) => [c.id, c])),
    [allCollections],
  );
  const tagsById = useMemo(
    () => new Map((allTags ?? []).map((tag) => [tag.id, tag])),
    [allTags],
  );

  const resolveNodeSortMeta = useCallback(
    (node: FolderNode): SortableTreeChildMeta => {
      const type = node.type$.value;
      const dataId = node.data$.value ?? "";
      if (type === "folder") {
        return {
          id: node.id ?? "",
          isFolder: true,
          name: node.name$.value || t["Untitled"](),
        };
      }
      if (type === "doc") {
        const doc = docsById.get(dataId);
        return {
          id: node.id ?? dataId,
          isFolder: false,
          name: doc?.title$.value || t["Untitled"](),
          updatedAt:
            doc?.meta$.value.updatedDate ?? doc?.meta$.value.createDate ?? 0,
          createdAt: doc?.meta$.value.createDate ?? 0,
        };
      }
      if (type === "collection") {
        return {
          id: node.id ?? dataId,
          isFolder: false,
          name: collectionsById.get(dataId)?.name || t["Untitled"](),
        };
      }
      if (type === "tag") {
        return {
          id: node.id ?? dataId,
          isFolder: false,
          name: tagsById.get(dataId)?.name || t["Untitled"](),
        };
      }
      return {
        id: node.id ?? dataId,
        isFolder: false,
        name: dataId,
      };
    },
    [collectionsById, docsById, t, tagsById],
  );

  const filterVisibility = useMemo(() => {
    const trimmed = filterQuery.trim();
    if (!trimmed || !allFolderRows) return null;
    return computeTreeFilterVisibility(allFolderRows, trimmed, (row) => {
      if (row.type === "doc") {
        const doc = docsById.get(row.data);
        if (!doc || doc.trash$.value) return "";
        if (doc.docKind$ && doc.docKind$.value !== "content") return "";
        return doc.title$.value || "";
      }
      if (row.type === "collection") {
        return collectionsById.get(row.data)?.name || "";
      }
      if (row.type === "tag") {
        return tagsById.get(row.data)?.name || "";
      }
      return row.data;
    });
  }, [allFolderRows, collectionsById, docsById, filterQuery, tagsById]);

  const trashDocIds = useMemo(
    () => new Set((trashDocs ?? []).map((doc) => doc.id)),
    [trashDocs],
  );

  const isDocRenderable = useCallback(
    (docId: string): boolean => {
      if (!docId || trashDocIds.has(docId)) return false;
      if (allDocs === undefined) return true;
      const doc = docsById.get(docId);
      if (!doc || doc.trash$.value) return false;
      const docKind =
        docKinds?.get(docId) ??
        doc.docKind$?.value ??
        (docsService && typeof docsService.resolveDocKind === "function"
          ? docsService.resolveDocKind(docId)
          : undefined);
      if (docKind !== undefined && docKind !== "content") return false;
      return true;
    },
    [allDocs, docKinds, docsById, docsService, trashDocIds],
  );

  const isChildRenderable = useCallback(
    (node: FolderNode): boolean => {
      const type = node.type$.value;
      const dataId = node.data$.value;
      const targetWorkspaceId = node.targetWorkspaceId$.value;
      if (
        type !== "folder" &&
        filterVisibility &&
        node.id &&
        !filterVisibility.matchedNodeIds.has(node.id)
      ) {
        return false;
      }
      if (type === "folder") {
        if (filterVisibility && node.id) {
          return filterVisibility.visibleFolderIds.has(node.id);
        }
        return true;
      }
      if (type === "folder_link" || type === "workspace" || targetWorkspaceId) {
        return Boolean(targetWorkspaceId && dataId);
      }
      if (!dataId) return false;
      if (type === "doc") return isDocRenderable(dataId);
      if (type === "collection") {
        return allCollections === undefined
          ? true
          : collectionsById.has(dataId);
      }
      if (type === "tag") {
        return allTags === undefined ? true : tagsById.has(dataId);
      }
      return false;
    },
    [
      allCollections,
      allTags,
      collectionsById,
      filterVisibility,
      isDocRenderable,
      tagsById,
    ],
  );

  const canOrganize = useGuard("Workspace_Properties_Update");
  const canCreateDoc = useGuard("Workspace_CreateDoc");
  const isLocalWorkspace = workspaceService.workspace.flavour === "local";
  const canDropExternalFiles = Boolean(
    isLocalWorkspace || (canOrganize && canCreateDoc),
  );
  const highlightedDocIds =
    useLiveData(organizeService.recentlyImportedDocIds$) ??
    EMPTY_HIGHLIGHTED_DOC_IDS;
  const activeFileDropImport = useLiveData(
    organizeService.activeFileDropImport$,
  );
  const dropFilesIntoFolder = useFolderFileDrop();
  const handleDropExternalFiles = useCallback(
    (targetFolder: FolderNode, dropped: ExtractedDroppedFiles) => {
      void dropFilesIntoFolder(targetFolder, dropped);
    },
    [dropFilesIntoFolder],
  );

  const treeViewState = useMemo<OrganizeTreeViewState>(
    () => ({
      sortMode,
      isFiltering: Boolean(filterQuery.trim()),
      filterVisibility,
      resolveNodeSortMeta,
      isChildRenderable,
      isDocRenderable,
      highlightedDocIds,
      activeImportFolderId: activeFileDropImport?.folderId ?? null,
      canDropExternalFiles,
      onDropExternalFiles: handleDropExternalFiles,
    }),
    [
      activeFileDropImport?.folderId,
      canDropExternalFiles,
      filterQuery,
      filterVisibility,
      handleDropExternalFiles,
      highlightedDocIds,
      isChildRenderable,
      isDocRenderable,
      resolveNodeSortMeta,
      sortMode,
    ],
  );

  const rootChildren = useMemo(
    () => sortOrganizeItems(rawRootChildren, sortMode, resolveNodeSortMeta),
    [rawRootChildren, resolveNodeSortMeta, sortMode],
  );

  const handleRevealActiveDoc = useCallback(() => {
    if (!resolvedDocId) return;
    if (!sectionExpanded) {
      setSectionExpanded(true);
    }
    const ancestorIds =
      typeof folderTree.folderPathForLinkedDoc === "function"
        ? folderTree.folderPathForLinkedDoc(resolvedDocId)
        : [];
    if (ancestorIds.length > 0) {
      let cursor = ORGANIZE_ROOT_PATH;
      for (const id of ancestorIds) {
        cursor = [...cursor, `folder-${id}`];
        structureTreeStateService.setCollapsed(cursor, false);
      }
    } else {
      structureTreeStateService.setCollapsed(UNFILED_TREE_PATH, false);
    }
    requestAnimationFrame(() => {
      if (typeof document === "undefined") return;
      const selector = `[data-testid="structure-tree-doc-${CSS.escape(resolvedDocId)}"]`;
      document
        .querySelector<HTMLElement>(selector)
        ?.scrollIntoView({ block: "center", behavior: "smooth" });
    });
  }, [
    folderTree,
    resolvedDocId,
    sectionExpanded,
    setSectionExpanded,
    structureTreeStateService,
  ]);

  const handleCollapseAllFolders = useCallback(() => {
    if (typeof folderTree.allFolderPaths === "function") {
      for (const folderPath of folderTree.allFolderPaths()) {
        const treePath = [
          ...ORGANIZE_ROOT_PATH,
          ...folderPath.map((id) => `folder-${id}`),
        ];
        structureTreeStateService.setCollapsed(treePath, true);
      }
    }
    structureTreeStateService.setCollapsed(UNFILED_TREE_PATH, true);
  }, [folderTree, structureTreeStateService]);

  useEffect(() => {
    if (chrome !== "folders") return;
    return registerMyoxusCommand({
      id: "myoxus:reveal-active-doc",
      category: "myoxus:navigation",
      icon: <LocateIcon />,
      label: t["com.myoxus.sidebar.hierarchy.reveal-active"](),
      preconditionStrategy: () => Boolean(resolvedDocId),
      run: handleRevealActiveDoc,
    });
  }, [chrome, handleRevealActiveDoc, resolvedDocId, t]);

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

  const handleUnsupportedRootDrop = useCallback(() => {
    notify.error({
      title: t["com.myoxus.rootAppSidebar.organize.root-folder-only"](),
    });
  }, [t]);

  const handleCreateRootFolder = useCallback(() => {
    if (!canOrganize) return;
    const id = rootFolder.createFolder(
      t["com.myoxus.rootAppSidebar.organize.new-folders"](),
      rootFolder.indexAt("before"),
    );
    if (typeof id === "string") setCreatedFolderId(id);
    return id;
  }, [canOrganize, rootFolder, t]);

  const handleLinkDroppedOnRoot = useCallback(
    (entityType: FolderLinkType, entityId: string) => {
      if (!canOrganize) return;
      const id = rootFolder.createFolder(
        t["com.myoxus.rootAppSidebar.organize.new-folders"](),
        rootFolder.indexAt("before"),
      );
      if (typeof id !== "string") return;
      const created = folderTree.folderNode$?.(id)?.value;
      created?.createLink(entityType, entityId, created.indexAt("after"));
    },
    [canOrganize, folderTree, rootFolder, t],
  );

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

  const rootEmptyPlaceholder = (
    <StructureTreeEmptySection>
      <StructureTreeEmptySectionIcon>
        <FolderIcon />
      </StructureTreeEmptySectionIcon>
      <StructureTreeEmptySectionMessage>
        {t["com.myoxus.rootAppSidebar.organize.empty"]()}
      </StructureTreeEmptySectionMessage>
      {canOrganize ? (
        <StructureTreeEmptySectionAction onClick={handleCreateRootFolder}>
          {t["com.myoxus.rootAppSidebar.organize.empty.new-folders-button"]()}
        </StructureTreeEmptySectionAction>
      ) : null}
    </StructureTreeEmptySection>
  );

  const childNodes = rootChildren.map((child) => (
    <OrganizeChildDispatcher
      key={child.id ?? "root-child"}
      node={child}
      parentFolder={rootFolder}
      parentPath={ORGANIZE_ROOT_PATH}
      canOrganize={canOrganize}
      isRootParent
      onUnsupportedDrop={handleUnsupportedRootDrop}
      initialRenamingId={createdFolderId}
      onClearInitialRenaming={clearCreatedFolderId}
    />
  ));

  const sortLabelFor = useCallback(
    (mode: OrganizeTreeSortMode) => {
      switch (mode) {
        case "name-asc":
          return t["com.myoxus.sidebar.hierarchy.sort.name-asc"]();
        case "name-desc":
          return t["com.myoxus.sidebar.hierarchy.sort.name-desc"]();
        case "updated-desc":
          return t["com.myoxus.sidebar.hierarchy.sort.updated-desc"]();
        case "created-desc":
          return t["com.myoxus.sidebar.hierarchy.sort.created-desc"]();
        case "manual":
        default:
          return t["com.myoxus.sidebar.hierarchy.sort.manual"]();
      }
    },
    [t],
  );

  const foldersHeaderActions =
    chrome === "folders" ? (
      <Group
        wrap="nowrap"
        flex="0 0 auto"
        data-testid="sidebar-folders-toolbar"
      >
        <IconButton
          size="xs"
          variant={filterOpen || filterQuery ? "soft" : "plain"}
          icon={<SearchIcon />}
          aria-label={t["com.myoxus.sidebar.hierarchy.filter-toggle"]()}
          tooltip={t["com.myoxus.sidebar.hierarchy.filter-toggle"]()}
          onClick={() => {
            setFilterOpen((open) => {
              if (open) setFilterQuery("");
              return !open;
            });
          }}
          data-testid="sidebar-folders-filter-toggle"
        />
        <Menu
          items={
            <MenuPanel>
              {VALID_SORT_MODES.map((mode) => (
                <MenuItem
                  key={mode}
                  selected={sortMode === mode}
                  onSelect={() => handleSortModeChange(mode)}
                  data-testid={`sidebar-folders-sort-${mode}`}
                >
                  {sortLabelFor(mode)}
                </MenuItem>
              ))}
            </MenuPanel>
          }
        >
          <IconButton
            size="xs"
            variant={sortMode !== "manual" ? "soft" : "plain"}
            icon={<SortIcon />}
            aria-label={t["com.myoxus.sidebar.hierarchy.sort.label"]()}
            tooltip={t["com.myoxus.sidebar.hierarchy.sort.label"]()}
            data-testid="sidebar-folders-sort-trigger"
          />
        </Menu>
        {resolvedDocId ? (
          <IconButton
            size="xs"
            variant="plain"
            icon={<LocateIcon />}
            aria-label={t["com.myoxus.sidebar.hierarchy.reveal-active"]()}
            tooltip={t["com.myoxus.sidebar.hierarchy.reveal-active"]()}
            onClick={handleRevealActiveDoc}
            data-testid="sidebar-folders-reveal-active"
          />
        ) : null}
        <IconButton
          size="xs"
          variant="plain"
          icon={<CollapseIcon />}
          aria-label={t["com.myoxus.common.collapse-all"]()}
          tooltip={t["com.myoxus.common.collapse-all"]()}
          onClick={handleCollapseAllFolders}
          data-testid="sidebar-folders-collapse-all"
        />
      </Group>
    ) : null;

  const treeContent = isLoading ? (
    <StructureTreeLoading />
  ) : chrome === "section" || chrome === "plain" ? (
    <OrganizeTreeViewContext.Provider value={treeViewState}>
      <StructureTreeRoot density="compact" placeholder={rootEmptyPlaceholder}>
        {childNodes}
      </StructureTreeRoot>
    </OrganizeTreeViewContext.Provider>
  ) : (
    <OrganizeTreeViewContext.Provider value={treeViewState}>
      <StructureTreeRoot density="compact">
        <StructureTreeNode
          name={workspaceName}
          icon={HomeNodeIcon}
          collapsed={false}
          setCollapsed={NOOP_COLLAPSE}
          collapsible={false}
          canAcceptChildDrop={canOrganize}
          reorderable={false}
          dndData={rootDndData}
          canDrop={(args) => canOrganize && canDropOnOrganizeRoot(args)}
          dropEffect={resolveRootDropEffect}
          onDrop={(data) => {
            if (!canOrganize) return;
            applyOrganizeRootDrop(
              rootFolder,
              data,
              handleUnsupportedRootDrop,
              handleLinkDroppedOnRoot,
            );
          }}
          onClick={() => navigate.jumpToWorkspaceOverview(workspaceId)}
          operations={rootOperations}
          data-testid={`structure-tree-workspace-${workspaceId}`}
        >
          {childNodes}
        </StructureTreeNode>
        {chrome === "folders" && linkedDocIds ? (
          <UnfiledDocsBranch
            filterQuery={filterQuery}
            linkedDocIds={linkedDocIds}
            sortMode={sortMode}
          />
        ) : null}
      </StructureTreeRoot>
    </OrganizeTreeViewContext.Provider>
  );

  if (chrome === "folders") {
    return (
      <Stack
        flex="1 1 auto"
        gap={0}
        mih={0}
        style={{ overflow: "hidden" }}
        data-testid="structure-tree-organize"
      >
        <SidebarNavSectionHeading
          expanded={sectionExpanded}
          onToggle={toggleSectionExpanded}
          action={sectionExpanded ? foldersHeaderActions : undefined}
        >
          {t["com.myoxus.sidebar.hierarchy.folders"]()}
        </SidebarNavSectionHeading>
        {sectionExpanded && filterOpen ? (
          <Box flex="0 0 auto" px="xs" pb="xs">
            <SearchInput
              block
              clearable
              autoFocus
              value={filterQuery}
              onChange={setFilterQuery}
              placeholder={t[
                "com.myoxus.sidebar.hierarchy.filter-placeholder"
              ]()}
              aria-label={t[
                "com.myoxus.sidebar.hierarchy.filter-placeholder"
              ]()}
              data-testid="sidebar-folders-filter-input"
            />
          </Box>
        ) : null}
        <SidebarNavSectionBody expanded={sectionExpanded} scrollable>
          {treeContent}
        </SidebarNavSectionBody>
      </Stack>
    );
  }

  return (
    <div data-testid="structure-tree-organize">
      {chrome === "section" ? (
        <SidebarNavSectionHeading
          expanded={sectionExpanded}
          onToggle={toggleSectionExpanded}
        >
          {t["com.myoxus.rootAppSidebar.organize"]()}
        </SidebarNavSectionHeading>
      ) : null}

      {chrome === "plain" ? (
        treeContent
      ) : (
        <Collapse expanded={sectionExpanded} keepMounted>
          {treeContent}
        </Collapse>
      )}
    </div>
  );
}
