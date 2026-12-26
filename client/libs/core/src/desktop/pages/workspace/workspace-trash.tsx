// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  createDocExplorerContext,
  DocExplorerContext,
  DocsExplorer,
} from "@myoxus/core/components/explorer/pages-view";
import { useDocumentOperations } from "@myoxus/core/components/hooks/myoxus/use-document-operations";
import {
  useMutateQueryResource,
  useMutation,
} from "@myoxus/core/components/hooks/use-mutation";
import { CollectionRulesService } from "@myoxus/core/modules/collection-rules";
import { getDatabaseWorkspaceAvailability } from "@myoxus/core/modules/database/availability";
import { DocsService, type ResolvedDocKind } from "@myoxus/core/modules/doc";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { FavoriteService } from "@myoxus/core/modules/favorite";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { WorkspacePermissionService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import * as WB from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  cleanupDatabasePageProjections,
  DatabasePagesService,
  useTrashedDatabasePages,
} from "@myoxus/core/modules/workspace-pages";
import {
  databasesQuery,
  deleteDatabasePermanentlyMutation,
  trashedDatabasesQuery,
  workspaceUserTrashDocIdsQuery,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { DeleteIcon, DeletePermanentlyIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useServices } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { useEffect, useMemo, useState } from "react";

import { TrashDatabaseList } from "./trash-database-list";

const makeTrashContext = () =>
  createDocExplorerContext({
    displayProperties: ["system:createdAt", "system:updatedAt", "system:tags"],
    quickDeletePermanently: true,
    quickFavorite: false,
    quickRestore: true,
    quickSelect: true,
    showDocPreview: false,
    showDragHandle: true,
    showMoreOperation: false,
    groupBy: undefined,
    orderBy: undefined,
  });

export function TrashHeader(p: {
  canEmptyTrash: boolean;
  itemCount: number;
  onEmptyTrash: () => void;
}) {
  const t = useI18n();
  const label = t["com.myoxus.trashOperation.itemCount"]({
    count: String(p.itemCount),
  });
  return (
    <UI.WorkbenchHeaderFrame
      data-myoxus-ui-role="trash-header-frame"
      right={
        p.canEmptyTrash ? (
          <UI.Button
            data-myoxus-ui-role="trash-empty-button"
            data-testid="empty-trash-button"
            onClick={p.onEmptyTrash}
            prefix={<DeletePermanentlyIcon />}
            variant="destructive"
          >
            {t["com.myoxus.trashOperation.emptyTrash"]()}
          </UI.Button>
        ) : null
      }
      title={
        <UI.WorkbenchHeaderTitleCluster data-myoxus-ui-role="trash-title-cluster">
          <UI.WorkbenchHeaderContextPath
            current={t["com.myoxus.workspaceSubPath.trash"]()}
            data-myoxus-ui-role="trash-header-title"
            parents={[
              <UI.Text
                key="all-content"
                component={WB.WorkbenchLink}
                inherit
                to="/all"
                data-testid="trash-breadcrumb-all"
              >
                {t["All content"]()}
              </UI.Text>,
            ]}
          />
          <UI.Badge
            aria-label={label}
            data-myoxus-ui-role="trash-count-badge"
            surface="floating"
            tone="neutral"
          >
            {label}
          </UI.Badge>
        </UI.WorkbenchHeaderTitleCluster>
      }
    />
  );
}

export function EmptyTrashState() {
  const t = useI18n();
  return (
    <UI.PageContentRail
      centerContent
      data-myoxus-ui-role="trash-empty-state-rail"
      fill
      width="wide"
    >
      <UI.EmptyState
        data-myoxus-ui-role="trash-empty-state"
        data-testid="trash-empty-state"
        description={t["com.myoxus.workspaceSubPath.trash.empty-description"]()}
        title={
          <UI.EmptyStateTitle icon={<DeleteIcon />}>
            {t["com.myoxus.workspaceSubPath.trash"]()}
          </UI.EmptyStateTitle>
        }
      />
    </UI.PageContentRail>
  );
}

async function purgeAllTrashedItems(p: {
  cleanupDb: (id: string) => void;
  databases: ReadonlyArray<{ editRevision: number; id: string }>;
  docIds: string[];
  emptyDocs: (ids: string[]) => Promise<unknown>;
  purgeDatabase: (v: {
    input: { databaseId: string; expectedEditRevision: number; force: boolean };
  }) => Promise<unknown>;
}) {
  let removed = 0;
  let failed = false;
  if (p.docIds.length > 0) {
    try {
      const n = await p.emptyDocs(p.docIds);
      if (typeof n === "number") removed += n;
    } catch {
      failed = true;
    }
  }
  const dbRes = await Promise.allSettled(
    p.databases.map(async (db) => {
      await p.purgeDatabase({
        input: {
          databaseId: db.id,
          expectedEditRevision: db.editRevision,
          force: false,
        },
      });
      p.cleanupDb(db.id);
      removed += 1;
    }),
  );
  return {
    failed: failed || dbRes.some((r) => r.status === "rejected"),
    removed,
  };
}

/** Workspace Trash route built on unified `DocsExplorer` + `TrashDatabaseList`. */
export function TrashPage() {
  const t = useI18n();
  const svc = useServices({
    CollectionRulesService,
    DatabasePagesService,
    DocsService,
    DocumentMetadataCacheService,
    FavoriteService,
    GlobalContextService,
    OrganizeService,
    WorkspacePermissionService,
    WorkspaceServerService,
    WorkspaceService,
  });
  const perm = svc.workspacePermissionService.permission;
  const isCloudWorkspace = svc.workspaceService.workspace.flavour !== "local";
  const serverWsId = getDatabaseWorkspaceAvailability(
    svc.workspaceService.workspace,
  ).serverWorkspaceId;
  const trashedDbs = useTrashedDatabasePages(serverWsId);
  const purgeDb = useMutation({ mutation: deleteDatabasePermanentlyMutation });
  const refresh = useMutateQueryResource();
  const ops = useDocumentOperations();
  const modal = UI.useConfirmModal();
  const routeActive = WB.useIsActiveView();
  const [ctx] = useState(makeTrashContext);

  const isAdmin = useLiveData(perm.isAdmin$);
  const isOwner = useLiveData(perm.isOwner$);
  const canManage = Boolean(isAdmin || isOwner);
  const trashRecords = useLiveData(svc.docsService.list.trashDocs$);
  const docKinds = useLiveData(
    useMemo(
      () =>
        LiveData.from<ReadonlyMap<string, ResolvedDocKind>>(
          svc.docsService.docKinds$(),
          new Map(),
        ),
      [svc.docsService],
    ),
  );
  const metadataIndexState = useLiveData(
    useMemo(
      () => svc.documentMetadataCacheService.watchIndexState(),
      [svc.documentMetadataCacheService],
    ),
  );
  const [serverTrashRefreshTick, setServerTrashRefreshTick] = useState(0);
  const [serverTrashState, setServerTrashState] = useState<{
    ids: ReadonlySet<string> | null;
    status: "idle" | "loading" | "ready" | "error";
  }>({
    ids: null,
    status: isCloudWorkspace ? "loading" : "ready",
  });
  const trashRecordIdsKey = useMemo(
    () =>
      [...new Set(trashRecords.map((record) => record.id))].sort().join(","),
    [trashRecords],
  );
  // In Cloud workspaces `documentMetadataIndex` omits trashed rows (`deleted_at IS NOT NULL`),
  // so `/trash` queries the server-authoritative `userTrashDocIds` allowlist
  // (`doc_kind IN ('content', 'template')`) and falls back to resolved local/offline
  // `docKind` only when the server is unreachable or before SQL trash projection catches up.
  useEffect(() => {
    if (!isCloudWorkspace) {
      setServerTrashState({ ids: null, status: "ready" });
      return;
    }
    const server = svc.workspaceServerService.server;
    const workspaceId = serverWsId ?? svc.workspaceService.workspace.id;
    if (!server || !workspaceId) {
      setServerTrashState({ ids: null, status: "error" });
      return;
    }
    const controller = new AbortController();
    setServerTrashState((previous) =>
      previous.status === "ready"
        ? previous
        : { ids: previous.ids, status: "loading" },
    );
    void server
      .gql({
        query: workspaceUserTrashDocIdsQuery,
        variables: { workspaceId },
        context: { signal: controller.signal },
      })
      .then((response) => {
        if (controller.signal.aborted) return;
        setServerTrashState({
          ids: new Set(response.workspace?.userTrashDocIds ?? []),
          status: "ready",
        });
      })
      .catch(() => {
        if (controller.signal.aborted) return;
        setServerTrashState((previous) => ({
          ids: previous.ids,
          status: "error",
        }));
      });
    return () => controller.abort();
  }, [
    isCloudWorkspace,
    metadataIndexState.generation,
    routeActive,
    serverTrashRefreshTick,
    serverWsId,
    svc.workspaceServerService.server,
    svc.workspaceService.workspace.id,
    trashRecordIdsKey,
  ]);
  const docTitles = useLiveData(
    useMemo(
      () =>
        LiveData.computed((get) => {
          const map = new Map<string, string>();
          for (const [id, doc] of get(svc.docsService.list.docsMap$)) {
            map.set(id, get(doc.title$)?.trim() ?? "");
          }
          return map;
        }),
      [svc.docsService],
    ),
  );
  const [searchQuery, setSearchQuery] = useState("");
  const [rawGroups, setRawGroups] = useState<
    Array<{ items: string[]; key: string }>
  >([]);
  const isUserTrashDoc = useMemo(() => {
    const isContentOrTemplate = (docId: string) => {
      const kind = docKinds.get(docId) ?? svc.docsService.resolveDocKind(docId);
      return kind === "content" || kind === "template";
    };
    return (docId: string): boolean => {
      if (!isCloudWorkspace) {
        return isContentOrTemplate(docId);
      }
      if (serverTrashState.status === "ready" && serverTrashState.ids) {
        return serverTrashState.ids.has(docId) || isContentOrTemplate(docId);
      }
      if (serverTrashState.status === "error") {
        return isContentOrTemplate(docId);
      }
      // Fail closed while the initial server-authoritative trash list is still loading.
      return false;
    };
  }, [docKinds, isCloudWorkspace, serverTrashState, svc.docsService]);
  const docIds = useMemo(
    () => [
      ...new Set(
        trashRecords
          .map((record) => record.id)
          .filter((docId) => isUserTrashDoc(docId)),
      ),
    ],
    [isUserTrashDoc, trashRecords],
  );
  const allowedDocGroups = useMemo(
    () =>
      rawGroups
        .map((group) => ({
          ...group,
          items: group.items.filter((docId) => isUserTrashDoc(docId)),
        }))
        .filter((group) => group.items.length > 0),
    [isUserTrashDoc, rawGroups],
  );
  const totalCount = docIds.length + trashedDbs.records.length;
  const trashDocCheckReady =
    !isCloudWorkspace ||
    trashRecords.length === 0 ||
    serverTrashState.status === "ready" ||
    serverTrashState.status === "error";
  const isEmpty =
    totalCount === 0 &&
    trashDocCheckReady &&
    (trashedDbs.status === "ready" || trashedDbs.status === "refreshing");
  useEffect(() => perm.revalidate(), [perm]);
  useEffect(() => {
    const sub = svc.collectionRulesService
      .watch({
        filters: [
          { key: "trash", method: "is", type: "system", value: "true" },
        ],
        orderBy: { desc: true, key: "updatedAt", type: "system" },
      })
      .subscribe(({ groups }) => setRawGroups(groups));
    return () => sub.unsubscribe();
  }, [svc.collectionRulesService]);

  const untitled = t["Untitled"]();
  const needle = searchQuery.trim().toLocaleLowerCase();

  const filteredDocGroups = useMemo(() => {
    if (!needle) return allowedDocGroups;
    return allowedDocGroups
      .map((group) => ({
        ...group,
        items: group.items.filter((docId) =>
          (docTitles.get(docId) || untitled)
            .toLocaleLowerCase()
            .includes(needle),
        ),
      }))
      .filter((group) => group.items.length > 0);
  }, [allowedDocGroups, docTitles, needle, untitled]);

  const filteredDocCount = useMemo(
    () => filteredDocGroups.reduce((sum, group) => sum + group.items.length, 0),
    [filteredDocGroups],
  );

  const filteredTrashedDbs = useMemo(
    () =>
      needle
        ? {
            ...trashedDbs,
            records: trashedDbs.records.filter((db) =>
              db.title.toLocaleLowerCase().includes(needle),
            ),
          }
        : trashedDbs,
    [needle, trashedDbs],
  );

  useEffect(() => {
    ctx.groups$.next(filteredDocGroups);
  }, [ctx.groups$, filteredDocGroups]);
  useEffect(() => {
    if (!routeActive) return;
    const gc = svc.globalContextService.globalContext;
    gc.isTrash.set(true);
    return () => gc.isTrash.set(false);
  }, [routeActive, svc.globalContextService.globalContext]);

  const askDanger = (
    title: string,
    description: string,
    confirmText: string,
    onConfirm: () => Promise<void>,
    onCancel?: () => void,
  ) =>
    modal.openConfirmModal({
      cancelText: t["Cancel"](),
      confirmButtonOptions: { variant: "error" },
      confirmText,
      description,
      onCancel,
      onConfirm,
      title,
    });
  const onRestore = (ids: string[]) => {
    ids.forEach((id) => ops.restoreFromTrash(id));
    setServerTrashRefreshTick((tick) => tick + 1);
    UI.notify({
      title: t["com.myoxus.toastMessage.restored"]({
        title: ids.length > 1 ? "docs" : "doc",
      }),
    });
  };
  const onDelete = (
    ids: string[],
    hooks?: { onAbort?: () => void; onFinished?: () => void },
  ) => {
    const targets = [...new Set(ids)].filter((id) => isUserTrashDoc(id));
    if (targets.length === 0) return;
    askDanger(
      `${t["com.myoxus.trashOperation.deletePermanently"]()}?`,
      t["com.myoxus.trashOperation.deleteDescription"](),
      t["com.myoxus.trashOperation.delete"](),
      async () => {
        await ops.permanentlyDeletePages(targets);
        setServerTrashRefreshTick((tick) => tick + 1);
        UI.notify({ title: t["com.myoxus.toastMessage.permanentlyDeleted"]() });
        hooks?.onFinished?.();
        modal.closeConfirmModal();
      },
      () => hooks?.onAbort?.(),
    );
  };
  const onEmpty = () => {
    if (totalCount === 0) return;
    askDanger(
      t["com.myoxus.trashOperation.emptyTrash.title"](),
      t["com.myoxus.trashOperation.emptyTrash.description"]({
        count: String(totalCount),
      }),
      t["com.myoxus.trashOperation.emptyTrash.confirm"](),
      async () => {
        const { failed, removed } = await purgeAllTrashedItems({
          cleanupDb: (id) =>
            cleanupDatabasePageProjections(
              id,
              svc.favoriteService,
              svc.organizeService,
            ),
          databases: trashedDbs.records,
          docIds,
          emptyDocs: ops.emptyTrash,
          purgeDatabase: purgeDb.trigger,
        });
        setServerTrashRefreshTick((tick) => tick + 1);
        if (serverWsId) {
          await Promise.all(
            [databasesQuery, trashedDatabasesQuery].map((q) =>
              refresh(q, (v) => v.workspaceId === serverWsId),
            ),
          );
          svc.databasePagesService.invalidate();
        }
        UI.notify({
          title: t["com.myoxus.toastMessage.trashEmptied"]({
            count: String(removed),
          }),
        });
        if (!failed) modal.closeConfirmModal();
        else
          UI.notify.error({
            title: t["com.myoxus.database.selector.error-title"](),
          });
      },
    );
  };

  return (
    <DocExplorerContext.Provider value={ctx}>
      <WB.ViewTitle title={t["Trash"]()} />
      <WB.ViewIcon icon="trash" />
      <WB.ViewHeader>
        <TrashHeader
          canEmptyTrash={totalCount > 0 && canManage}
          itemCount={totalCount}
          onEmptyTrash={onEmpty}
        />
      </WB.ViewHeader>
      <WB.ViewBody>
        {isEmpty ? (
          <EmptyTrashState />
        ) : (
          <UI.PageScrollViewport data-myoxus-ui-role="trash-page-scroll">
            <UI.PageContentRail
              data-myoxus-ui-role="trash-page-body"
              data-testid="trash-page-body"
              scroll
              width="wide"
            >
              <UI.Stack>
                <UI.ListViewToolbar
                  meta={
                    needle ? (
                      <UI.MyoxusText
                        tone="secondary"
                        typographySlot="body-small"
                      >
                        {t["com.myoxus.trashOperation.itemCount"]({
                          count: new Intl.NumberFormat(t.language).format(
                            filteredDocCount +
                              filteredTrashedDbs.records.length,
                          ),
                        })}
                      </UI.MyoxusText>
                    ) : undefined
                  }
                  search={
                    <UI.SearchInput
                      aria-label={t["com.myoxus.common.search"]()}
                      onChange={setSearchQuery}
                      placeholder={t["com.myoxus.common.search"]()}
                      value={searchQuery}
                    />
                  }
                />
                {needle &&
                filteredDocCount === 0 &&
                filteredTrashedDbs.records.length === 0 ? (
                  <UI.EmptyState
                    cta={
                      <UI.Button
                        onClick={() => setSearchQuery("")}
                        variant="secondary"
                      >
                        {t["com.myoxus.database.view.clear-search"]()}
                      </UI.Button>
                    }
                    description={t[
                      "com.myoxus.database.index.no-results-description"
                    ]()}
                    title={t["com.myoxus.cmdk.no-results"]()}
                  />
                ) : null}
                {filteredDocCount > 0 ? (
                  <UI.Stack>
                    <UI.SurfaceListHeader density="section">
                      <UI.SurfaceListHeaderTitle typographySlot="label-compact">
                        {t["com.myoxus.workspace-pages.kind.documents"]()}
                      </UI.SurfaceListHeaderTitle>
                      <UI.Badge surface="floating" tone="neutral">
                        {filteredDocCount}
                      </UI.Badge>
                    </UI.SurfaceListHeader>
                    <DocsExplorer
                      disableMultiDelete={!canManage}
                      excludeTrashedDocs={false}
                      listScrollOwner="parent"
                      onDelete={canManage ? onDelete : undefined}
                      onRestore={canManage ? onRestore : undefined}
                    />
                  </UI.Stack>
                ) : null}
                {serverWsId ? (
                  <TrashDatabaseList
                    canManage={canManage}
                    loadState={filteredTrashedDbs}
                    retry={trashedDbs.retry}
                    workspaceId={serverWsId}
                  />
                ) : null}
              </UI.Stack>
            </UI.PageContentRail>
          </UI.PageScrollViewport>
        )}
      </WB.ViewBody>
    </DocExplorerContext.Provider>
  );
}

export const Component = () => <TrashPage />;
