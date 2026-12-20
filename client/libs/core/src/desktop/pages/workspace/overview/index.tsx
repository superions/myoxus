// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { WorkspaceDBService } from "@myoxus/core/modules/db";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { TagService } from "@myoxus/core/modules/tag";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import {
  canonicalPublicWorkspaceUrl,
  WorkspaceShareSettingService,
} from "@myoxus/core/modules/share-setting";
import {
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
  WorkbenchLink,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  createOverviewDocumentMutation,
  deleteOverviewDocumentMutation,
  setOverviewPublicationMutation,
  workspaceOverviewSettingsQuery,
  type WorkspaceOverviewSettingsQuery,
} from "@myoxus/graphql";
import {
  ChevronRightIcon,
  DeleteIcon,
  EditIcon,
  ExportIcon,
  FolderIcon,
  GlobeIcon,
  ImportIcon,
  PlusIcon,
  SettingsIcon,
} from "@myoxus/icons/react";
import { useI18n } from "@myoxus/i18n";
import {
  LiveData,
  useLiveData,
  useServiceOptional,
  useServices,
} from "@myoxus/infra";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import {
  Badge,
  Button,
  Divider,
  EmptyState,
  Grid,
  Group,
  HeaderMenuButton,
  IconButton,
  ListPaginationBar,
  Loading,
  MenuItem,
  MenuPanel,
  MenuSeparator,
  NavLink,
  Modal,
  MyoxusText,
  MyoxusTitle,
  notify,
  PageContentRail,
  Stack,
  SettingsNotice,
  Switch,
  Text,
  Textarea,
  ThemedImg,
  useConfirmModal,
  WorkbenchHeaderContextPath,
  WorkbenchHeaderFrame,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router";
import { useSWRConfig } from "swr";

import { WorkspaceOverviewRegister } from "./register";
import { WorkspaceIntroduction } from "./introduction";
import { useWorkspaceOverviewRead } from "./read";
import { WorkspaceOverviewConfiguration } from "./configuration";
import {
  readRootOverviewDocId,
  resolveLocalFolderOverview,
  writeLocalRootOverviewDocId,
  type LocalOverviewDocMeta,
} from "./local-resolver";
import {
  countWorkspaceDescriptionCodepoints,
  MAX_WORKSPACE_DESCRIPTION_CODEPOINTS,
  normalizeWorkspaceDescription,
} from "./description";

function openInNewTab(url: string) {
  const opened = window.open(url, "_blank", "noopener,noreferrer");
  if (opened) opened.opener = null;
}

/**
 * Workspace and folder overview route (`/overview` and `/overview?folder=<id>`).
 *
 * Keeps `WorkbenchHeaderFrame`'s centered title/breadcrumb path visually
 * balanced by placing secondary actions (Configure, OKF bundle export/import)
 * inside a single `HeaderMenuButton` alongside the quiet public-status icon,
 * passing `headerMenuButton` as `returnFocusRef` to every launched modal.
 */
export const WorkspaceOverview = () => {
  const t = useI18n();
  const { openConfirmModal } = useConfirmModal();
  const { mutate } = useSWRConfig();
  const {
    workspaceService,
    workspaceServerService,
    workspaceShareSettingService,
    workspaceDBService,
    documentMetadataCacheService,
    tagService,
    organizeService,
    docsService,
  } = useServices({
    WorkspaceService,
    WorkspaceServerService,
    WorkspaceShareSettingService,
    WorkspaceDBService,
    DocumentMetadataCacheService,
    TagService,
    OrganizeService,
    DocsService,
  });
  const [params, setParams] = useSearchParams();
  const requestedOffset = Number(params.get("offset") ?? 0);
  const offset =
    Number.isSafeInteger(requestedOffset) && requestedOffset >= 0
      ? requestedOffset
      : 0;
  const folderId = params.get("folder");
  const workspace = workspaceService.workspace;
  const isLocalWorkspace = workspace.flavour === "local";
  const workspaceDialogService = useServiceOptional(WorkspaceDialogService);
  const canCreateDoc = useGuard("Workspace_CreateDoc");
  const server = useLiveData(workspaceServerService.server$);
  const account = useLiveData(server?.account$);
  const metadataState = useLiveData(
    documentMetadataCacheService.watchIndexState(),
  );
  const tagRevision = useLiveData(tagService.tagList.inventoryRevision$);
  const tagCatalog = useLiveData(tagService.tagList.catalogState$);
  const setting = workspaceShareSettingService.sharePreview;
  const publicAccess = useLiveData(setting.public$);
  const enableSharing = useLiveData(setting.enableSharing$);
  const name = useLiveData(setting.name$);
  const description = useLiveData(setting.description$);
  const publiclyAccessible = useLiveData(setting.publiclyAccessible$);
  const settingLoading = useLiveData(setting.isLoading$);
  const settingError = useLiveData(setting.error$);

  const foldersLoading = useLiveData(organizeService.folderTree.isLoading$);
  const folderRows = useLiveData(organizeService.folderTree.allFolderRows$);
  const allDocRecords = useLiveData(docsService.list.docs$);
  const docKinds$ = useMemo(
    () => LiveData.from(docsService.docKinds$(), new Map()),
    [docsService],
  );
  const docKinds = useLiveData(docKinds$);
  const [rootOverviewDocId, setRootOverviewDocId] = useState<string | null>(
    () => readRootOverviewDocId(workspace.rootYDoc),
  );
  useEffect(() => {
    const sync = () =>
      setRootOverviewDocId(readRootOverviewDocId(workspace.rootYDoc));
    sync();
    workspace.rootYDoc.on("update", sync);
    return () => {
      workspace.rootYDoc.off("update", sync);
    };
  }, [workspace.rootYDoc]);

  const resetPage = useCallback(() => {
    setParams((current) => {
      const next = new URLSearchParams(current);
      next.delete("offset");
      return next;
    });
  }, [setParams]);

  const read = useWorkspaceOverviewRead({
    server,
    accountId: account?.id,
    workspace,
    folders: workspaceDBService.getWorkspaceDbDoc("folders"),
    folderId,
    offset,
    metadataGeneration: metadataState.generation,
    tagRevision,
    visibilityKey: JSON.stringify([
      publicAccess,
      enableSharing,
      tagCatalog.tags.map((tag) => [
        tag.id,
        tag.value,
        tag.color,
        tag.archived,
      ]),
    ]),
    onResetPage: resetPage,
    enabled: !isLocalWorkspace,
  });

  const canEditRootSettings = useGuard("Workspace_Settings_Update", undefined, {
    enabled: !isLocalWorkspace,
  });
  const canOrganize = useGuard("Workspace_Properties_Update", undefined, {
    enabled: !isLocalWorkspace,
  });

  const localDocs = useMemo<LocalOverviewDocMeta[]>(() => {
    if (!isLocalWorkspace && !read.offline) {
      return [];
    }
    return allDocRecords.map((record) => {
      const meta = record.meta$.value;
      return {
        id: record.id,
        title: meta.title ?? "",
        createdAt: meta.createDate,
        updatedAt: meta.updatedDate ?? meta.createDate,
        trash: Boolean(meta.trash),
        docKind:
          docKinds.get(record.id) ?? docsService.resolveDocKind(record.id),
      };
    });
  }, [allDocRecords, docKinds, docsService, isLocalWorkspace, read.offline]);

  const useLocalFallback = isLocalWorkspace || read.offline;
  const localPage = useMemo(() => {
    if (!useLocalFallback || foldersLoading) {
      return undefined;
    }
    return resolveLocalFolderOverview({
      workspaceId: workspace.id,
      folderId,
      rows: folderRows,
      rootOverviewDocId,
      docs: localDocs,
      canEditOverview: isLocalWorkspace
        ? true
        : folderId
          ? Boolean(canOrganize)
          : Boolean(canEditRootSettings),
      offset,
    });
  }, [
    useLocalFallback,
    foldersLoading,
    workspace.id,
    folderId,
    folderRows,
    rootOverviewDocId,
    localDocs,
    isLocalWorkspace,
    canOrganize,
    canEditRootSettings,
    offset,
  ]);

  const page = useLocalFallback
    ? (localPage ?? undefined)
    : read.error
      ? undefined
      : read.data?.workspace?.overview;
  const reading = useLocalFallback
    ? Boolean(foldersLoading)
    : !page && (read.isLoading || read.isValidating);
  const loadFailed = useLocalFallback
    ? !foldersLoading && localPage === null
    : Boolean(read.error);

  const effectiveFolderId = page?.folder?.id ?? null;
  const canEditOverview = isLocalWorkspace
    ? true
    : effectiveFolderId
      ? Boolean(canOrganize)
      : Boolean(canEditRootSettings);
  const isCloudOffline = !isLocalWorkspace && read.offline;

  const number = useMemo(() => new Intl.NumberFormat(t.language), [t.language]);
  const overviewPath = (id?: string) =>
    id ? `/overview?${new URLSearchParams({ folder: id })}` : "/overview";

  const headerMenuButton = useRef<HTMLButtonElement>(null);
  const configurationId = useRef(0);
  const routeKey = JSON.stringify([
    server?.id,
    account?.id,
    workspace.id,
    folderId,
  ]);
  const [configuration, setConfiguration] = useState<{
    id: number;
    routeKey: string;
    folderId?: string;
    title: string;
    open: boolean;
  }>();
  const activeConfiguration =
    configuration?.routeKey === routeKey ? configuration : undefined;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [mutatingOverview, setMutatingOverview] = useState(false);
  const [pendingFocusDocId, setPendingFocusDocId] = useState<string | null>(
    null,
  );
  const editButtonRef = useRef<HTMLButtonElement>(null);
  const workspaceId = workspaceService.workspace.id;

  const settingsCacheKey = useMemo(
    () =>
      !isLocalWorkspace && server && account
        ? [
            workspaceOverviewSettingsQuery.id,
            server.id,
            server.baseUrl,
            account.id,
            workspace.id,
          ]
        : null,
    [account, isLocalWorkspace, server, workspace.id],
  );

  const syncOverviewRevision = useCallback(
    async (overviewRevision: number) => {
      if (settingsCacheKey) {
        await mutate<WorkspaceOverviewSettingsQuery>(
          settingsCacheKey,
          (cached) =>
            cached?.workspace?.overviewSettings
              ? {
                  workspace: {
                    ...cached.workspace,
                    overviewSettings: {
                      ...cached.workspace.overviewSettings,
                      revision: overviewRevision,
                    },
                  },
                }
              : cached,
          { revalidate: false },
        );
      }
      await read.refresh();
    },
    [mutate, read, settingsCacheKey],
  );

  const handleCreateOverview = useCallback(async () => {
    if (mutatingOverview || isCloudOffline || !canEditOverview) {
      return;
    }
    if (isLocalWorkspace) {
      try {
        const title =
          page?.folder?.name || workspace.meta.name || t["Untitled"]();
        const docId = docsService.createLocalOverviewDoc(title);
        if (effectiveFolderId) {
          organizeService.folderTree.setFolderOverviewDocId(
            effectiveFolderId,
            docId,
          );
        } else {
          writeLocalRootOverviewDocId(workspace.rootYDoc, docId);
        }
        setPendingFocusDocId(docId);
      } catch {
        notify.error({
          title:
            t["com.myoxus.workspace-overview.introduction.mutation-error"](),
        });
      }
      return;
    }
    if (!server) {
      return;
    }
    setMutatingOverview(true);
    try {
      const result = await server.gql({
        query: createOverviewDocumentMutation,
        variables: {
          workspaceId: workspace.id,
          folderId: effectiveFolderId,
        },
      });
      const createdId = result.createOverviewDocument.overview.resource.id;
      setPendingFocusDocId(createdId);
      await syncOverviewRevision(
        result.createOverviewDocument.overviewRevision,
      );
    } catch {
      notify.error({
        title: t["com.myoxus.workspace-overview.introduction.mutation-error"](),
      });
    } finally {
      setMutatingOverview(false);
    }
  }, [
    canEditOverview,
    docsService,
    effectiveFolderId,
    isCloudOffline,
    isLocalWorkspace,
    mutatingOverview,
    organizeService,
    page?.folder?.name,
    server,
    syncOverviewRevision,
    t,
    workspace.id,
    workspace.meta.name,
    workspace.rootYDoc,
  ]);

  const handleDeleteOverview = useCallback(() => {
    if (
      mutatingOverview ||
      isCloudOffline ||
      !canEditOverview ||
      !page?.introduction
    ) {
      return;
    }
    const targetDocId = page.introduction.resource.id;
    openConfirmModal({
      title:
        t["com.myoxus.workspace-overview.introduction.delete-confirm-title"](),
      description:
        t[
          "com.myoxus.workspace-overview.introduction.delete-confirm-description"
        ](),
      confirmText: t["Delete"](),
      cancelText: t["Cancel"](),
      confirmButtonOptions: { variant: "error" },
      onConfirm: async () => {
        if (isLocalWorkspace) {
          if (effectiveFolderId) {
            organizeService.folderTree.setFolderOverviewDocId(
              effectiveFolderId,
              null,
            );
          } else {
            writeLocalRootOverviewDocId(workspace.rootYDoc, null);
          }
          docsService.deleteLocalOverviewDocs([targetDocId]);
          return;
        }
        if (!server) {
          return;
        }
        setMutatingOverview(true);
        try {
          const result = await server.gql({
            query: deleteOverviewDocumentMutation,
            variables: {
              workspaceId: workspace.id,
              folderId: effectiveFolderId,
            },
          });
          await syncOverviewRevision(
            result.deleteOverviewDocument.overviewRevision,
          );
        } catch {
          notify.error({
            title:
              t["com.myoxus.workspace-overview.introduction.mutation-error"](),
          });
        } finally {
          setMutatingOverview(false);
        }
      },
    });
  }, [
    canEditOverview,
    docsService,
    effectiveFolderId,
    isCloudOffline,
    isLocalWorkspace,
    mutatingOverview,
    openConfirmModal,
    organizeService,
    page?.introduction,
    server,
    syncOverviewRevision,
    t,
    workspace.id,
    workspace.rootYDoc,
  ]);

  const handleTogglePublication = useCallback(
    async (nextPublished: boolean) => {
      if (
        mutatingOverview ||
        isCloudOffline ||
        isLocalWorkspace ||
        !canEditOverview ||
        !server
      ) {
        return;
      }
      setMutatingOverview(true);
      try {
        const result = await server.gql({
          query: setOverviewPublicationMutation,
          variables: {
            workspaceId: workspace.id,
            folderId: effectiveFolderId,
            published: nextPublished,
          },
        });
        await syncOverviewRevision(
          result.setOverviewPublication.overviewRevision,
        );
      } catch {
        notify.error({
          title:
            t["com.myoxus.workspace-overview.introduction.mutation-error"](),
        });
      } finally {
        setMutatingOverview(false);
      }
    },
    [
      canEditOverview,
      effectiveFolderId,
      isCloudOffline,
      isLocalWorkspace,
      mutatingOverview,
      server,
      syncOverviewRevision,
      t,
      workspace.id,
    ],
  );

  const publicUrl = useMemo(() => {
    if (isLocalWorkspace) return null;
    const baseUrl = workspaceServerService.server?.baseUrl;
    if (!baseUrl) return null;
    const url = new URL(canonicalPublicWorkspaceUrl({ baseUrl, workspaceId }));
    if (page?.folder) url.searchParams.set("folder", page.folder.id);
    return url.toString();
  }, [
    isLocalWorkspace,
    workspaceId,
    workspaceServerService.server?.baseUrl,
    page?.folder,
  ]);
  const publicAvailable =
    !isLocalWorkspace &&
    !isCloudOffline &&
    !reading &&
    !!page &&
    !settingLoading &&
    settingError === null &&
    publiclyAccessible === true &&
    publicUrl;
  const count = countWorkspaceDescriptionCodepoints(draft);
  const overLimit = count > MAX_WORKSPACE_DESCRIPTION_CODEPOINTS;

  const openEditor = useCallback(() => {
    setDraft(description ?? "");
    setEditing(true);
  }, [description]);

  const save = useCallback(async () => {
    const normalized = normalizeWorkspaceDescription(draft);
    if (
      saving ||
      countWorkspaceDescriptionCodepoints(normalized) >
        MAX_WORKSPACE_DESCRIPTION_CODEPOINTS
    ) {
      return;
    }
    setSaving(true);
    try {
      await setting.setDescription(normalized);
      setEditing(false);
    } catch {
      notify.error({
        title: t["com.myoxus.workspace-overview.modal.save-error"](),
      });
    } finally {
      setSaving(false);
    }
  }, [draft, saving, setting, t]);

  const status =
    settingLoading || settingError !== null || publiclyAccessible === null
      ? t["com.myoxus.workspace-overview.public-status.unavailable"]()
      : publiclyAccessible
        ? t["com.myoxus.workspace-overview.public-status.public"]()
        : t["com.myoxus.workspace-overview.public-status.private"]();

  const hasIntroductionSection = Boolean(
    page &&
    (page.introduction ||
      (page.introductionUnavailable && canEditRootSettings) ||
      canEditOverview),
  );

  const hasHeaderMenuItems =
    !isLocalWorkspace &&
    (canEditRootSettings || Boolean(workspaceDialogService));

  return (
    <>
      <ViewTitle
        title={page?.folder?.name ?? t["com.myoxus.workspace-overview.title"]()}
      />
      <ViewIcon icon="home" />
      <ViewHeader>
        <WorkbenchHeaderFrame
          right={
            !isLocalWorkspace ? (
              <Group gap="xs" wrap="nowrap">
                <IconButton
                  aria-label={
                    publicAvailable
                      ? t["com.myoxus.workspace-overview.public-status.open"]()
                      : status
                  }
                  icon={<GlobeIcon aria-hidden="true" />}
                  tooltip={
                    publicAvailable
                      ? t["com.myoxus.workspace-overview.public-status.open"]()
                      : status
                  }
                  disabled={!publicAvailable}
                  variant={publicAvailable ? "soft" : "plain"}
                  onClick={() => {
                    if (publicAvailable) openInNewTab(publicAvailable);
                  }}
                />
                {hasHeaderMenuItems ? (
                  <HeaderMenuButton
                    ref={headerMenuButton}
                    ariaLabel={t["com.myoxus.common.open-menu"]()}
                    data-testid="workspace-overview-header-menu-trigger"
                    items={
                      <MenuPanel>
                        {canEditRootSettings ? (
                          <MenuItem
                            data-testid="workspace-overview-configure"
                            prefixIcon={<SettingsIcon />}
                            disabled={!page || isCloudOffline}
                            onSelect={() => {
                              if (!page || isCloudOffline) return;
                              setConfiguration({
                                id: ++configurationId.current,
                                routeKey,
                                folderId: page.folder?.id,
                                title:
                                  page.folder?.name ||
                                  name ||
                                  workspace.meta.name ||
                                  t["Untitled"](),
                                open: true,
                              });
                            }}
                          >
                            {t[
                              "com.myoxus.workspace-overview.configuration.open"
                            ]()}
                          </MenuItem>
                        ) : null}
                        {canEditRootSettings && workspaceDialogService ? (
                          <MenuSeparator />
                        ) : null}
                        {workspaceDialogService ? (
                          <>
                            <MenuItem
                              data-testid="workspace-overview-export-okf"
                              prefixIcon={<ExportIcon />}
                              disabled={!page || isCloudOffline}
                              onSelect={() => {
                                if (!page || isCloudOffline) return;
                                workspaceDialogService.open(
                                  "okf-bundle-export",
                                  {
                                    folderId: page.folder?.id ?? null,
                                    allowScopeSelection: !page.folder,
                                    returnFocusRef: headerMenuButton,
                                  },
                                );
                              }}
                            >
                              {t["com.myoxus.okf-bundle.export.action"]()}
                            </MenuItem>
                            {canCreateDoc && canOrganize ? (
                              <MenuItem
                                data-testid="workspace-overview-import-okf"
                                prefixIcon={<ImportIcon />}
                                disabled={!page || isCloudOffline}
                                onSelect={() => {
                                  if (!page || isCloudOffline) return;
                                  workspaceDialogService.open(
                                    "okf-bundle-import",
                                    {
                                      targetFolderId: page.folder?.id ?? null,
                                      returnFocusRef: headerMenuButton,
                                    },
                                    (result) => {
                                      if (result?.imported) {
                                        void read.refresh();
                                      }
                                    },
                                  );
                                }}
                              >
                                {t["com.myoxus.okf-bundle.import.action"]()}
                              </MenuItem>
                            ) : null}
                          </>
                        ) : null}
                      </MenuPanel>
                    }
                  />
                ) : null}
              </Group>
            ) : null
          }
          title={
            <WorkbenchHeaderContextPath
              current={
                page?.folder?.name ?? t["com.myoxus.workspace-overview.title"]()
              }
              parents={
                page?.folder
                  ? [
                      <Text
                        component={WorkbenchLink}
                        inherit
                        key="workspace"
                        to="/overview"
                      >
                        {name || workspace.meta.name}
                      </Text>,
                      ...page.breadcrumbs.slice(0, -1).map((folder) => (
                        <Text
                          component={WorkbenchLink}
                          inherit
                          key={folder.id}
                          to={overviewPath(folder.id)}
                        >
                          {folder.name}
                        </Text>
                      )),
                    ]
                  : []
              }
            />
          }
        />
      </ViewHeader>
      {!isLocalWorkspace && activeConfiguration && canEditRootSettings ? (
        <WorkspaceOverviewConfiguration
          key={`${routeKey}:${activeConfiguration.id}`}
          open={activeConfiguration.open}
          folderId={activeConfiguration.folderId}
          scopeTitle={activeConfiguration.title}
          returnFocusRef={headerMenuButton}
          onOpenChange={(open) =>
            setConfiguration((current) =>
              current?.id === activeConfiguration.id
                ? { ...current, open }
                : current,
            )
          }
          onSaved={resetPage}
        />
      ) : null}
      <ViewBody>
        <PageContentRail
          fill
          scroll
          spacious
          width="data"
          data-testid="workspace-overview"
        >
          <Stack>
            <Stack>
              <Group
                align="center"
                data-testid="workspace-overview-metadata-header"
              >
                <MyoxusText typographySlot="caption" tone="secondary">
                  {page?.folder
                    ? t["com.myoxus.sidebar.hierarchy.folders"]()
                    : t["com.myoxus.settings.workspace"]()}
                </MyoxusText>
                {!isLocalWorkspace ? (
                  <Badge
                    tone={
                      publiclyAccessible === true &&
                      !settingLoading &&
                      settingError === null
                        ? "success"
                        : "neutral"
                    }
                  >
                    {status}
                  </Badge>
                ) : null}
              </Group>
              <MyoxusTitle order={1}>
                {page?.folder?.name || name || workspace.meta.name}
              </MyoxusTitle>
              {!isLocalWorkspace && (!folderId || (page && !page.folder)) ? (
                <Group align="flex-start" wrap="nowrap">
                  <MyoxusText component="p" preserveWhitespace tone="secondary">
                    {description ||
                      t["com.myoxus.workspace-overview.description.empty"]()}
                  </MyoxusText>
                  {canEditRootSettings ? (
                    <IconButton
                      ref={editButtonRef}
                      aria-label={t[
                        "com.myoxus.workspace-overview.description.edit"
                      ]()}
                      tooltip={t[
                        "com.myoxus.workspace-overview.description.edit"
                      ]()}
                      disabled={isCloudOffline}
                      onClick={openEditor}
                    >
                      <EditIcon aria-hidden="true" />
                    </IconButton>
                  ) : null}
                </Group>
              ) : null}
            </Stack>
            <Divider />
            {loadFailed ? (
              <EmptyState
                role="alert"
                media={
                  <ThemedImg
                    fluid
                    alt=""
                    lightSrc={getArtworkUrl("not-found")}
                  />
                }
                title={t["com.myoxus.workspace-overview.load-error"]()}
                cta={
                  !isLocalWorkspace ? (
                    <Button
                      onClick={() => {
                        void read.refresh();
                      }}
                    >
                      {t["Retry"]()}
                    </Button>
                  ) : undefined
                }
              />
            ) : reading || !page ? (
              <Loading />
            ) : (
              <>
                {isCloudOffline ? (
                  <SettingsNotice
                    role="status"
                    data-testid="workspace-overview-offline-notice"
                  >
                    {t[
                      "com.myoxus.workspace-overview.introduction.offline-hint"
                    ]()}
                  </SettingsNotice>
                ) : null}
                {page.incomplete ? (
                  <SettingsNotice
                    tone="warning"
                    role="status"
                    data-testid="workspace-overview-incomplete-notice"
                  >
                    {t["com.myoxus.workspace-overview.incomplete-warning"]()}
                  </SettingsNotice>
                ) : null}
                {hasIntroductionSection || page.children.length ? (
                  <Grid>
                    {hasIntroductionSection ? (
                      <Grid.Col span={page.children.length ? 8 : 12}>
                        <Stack>
                          {page.introduction ? (
                            <>
                              <Group
                                justify="space-between"
                                align="center"
                                wrap="wrap"
                              >
                                <MyoxusTitle
                                  order={2}
                                  typographySlot="caption"
                                  tone="secondary"
                                >
                                  {t[
                                    "com.myoxus.workspace-overview.introduction.heading"
                                  ]()}
                                </MyoxusTitle>
                                {canEditOverview ? (
                                  <Group align="center" wrap="nowrap">
                                    {!isLocalWorkspace ? (
                                      <Switch
                                        data-testid="workspace-overview-publish-switch"
                                        checked={Boolean(
                                          page.introduction.published,
                                        )}
                                        disabled={
                                          mutatingOverview ||
                                          isCloudOffline ||
                                          (!page.introduction.published &&
                                            publiclyAccessible !== true)
                                        }
                                        onChange={(checked) => {
                                          void handleTogglePublication(checked);
                                        }}
                                      >
                                        {t[
                                          "com.myoxus.workspace-overview.introduction.publish"
                                        ]()}
                                      </Switch>
                                    ) : null}
                                    <IconButton
                                      data-testid="workspace-overview-delete-button"
                                      aria-label={t[
                                        "com.myoxus.workspace-overview.introduction.delete"
                                      ]()}
                                      tooltip={
                                        isCloudOffline
                                          ? t[
                                              "com.myoxus.workspace-overview.introduction.offline-hint"
                                            ]()
                                          : t[
                                              "com.myoxus.workspace-overview.introduction.delete"
                                            ]()
                                      }
                                      disabled={
                                        mutatingOverview || isCloudOffline
                                      }
                                      onClick={handleDeleteOverview}
                                    >
                                      <DeleteIcon aria-hidden="true" />
                                    </IconButton>
                                  </Group>
                                ) : null}
                              </Group>
                              {!isLocalWorkspace &&
                              canEditOverview &&
                              !isCloudOffline &&
                              !page.introduction.published &&
                              publiclyAccessible === false ? (
                                <MyoxusText
                                  typographySlot="caption"
                                  tone="secondary"
                                >
                                  {t[
                                    "com.myoxus.workspace-overview.introduction.publish-requires-public-workspace"
                                  ]()}
                                </MyoxusText>
                              ) : null}
                              <WorkspaceIntroduction
                                key={`${page.introduction.resource.workspaceId}:${page.introduction.resource.id}`}
                                docId={page.introduction.resource.id}
                                autoFocus={
                                  pendingFocusDocId ===
                                  page.introduction.resource.id
                                }
                                onAutoFocused={() => setPendingFocusDocId(null)}
                              />
                            </>
                          ) : page.introductionUnavailable &&
                            canEditRootSettings ? (
                            <>
                              <MyoxusTitle
                                order={2}
                                typographySlot="caption"
                                tone="secondary"
                              >
                                {t[
                                  "com.myoxus.workspace-overview.introduction.heading"
                                ]()}
                              </MyoxusTitle>
                              <SettingsNotice>
                                {t[
                                  "com.myoxus.workspace-overview.introduction.unavailable"
                                ]()}
                              </SettingsNotice>
                            </>
                          ) : canEditOverview ? (
                            <Group align="center">
                              <Button
                                data-testid="workspace-overview-create-button"
                                variant="secondary"
                                prefix={<PlusIcon aria-hidden="true" />}
                                disabled={mutatingOverview || isCloudOffline}
                                loading={mutatingOverview}
                                onClick={() => {
                                  void handleCreateOverview();
                                }}
                              >
                                {t[
                                  "com.myoxus.workspace-overview.introduction.create"
                                ]()}
                              </Button>
                            </Group>
                          ) : null}
                        </Stack>
                      </Grid.Col>
                    ) : null}
                    {page.children.length ? (
                      <Grid.Col span={hasIntroductionSection ? 4 : 12}>
                        <Stack
                          component="nav"
                          aria-label={t[
                            "com.myoxus.sidebar.hierarchy.folders"
                          ]()}
                        >
                          <Group justify="space-between" align="baseline">
                            <MyoxusTitle
                              order={2}
                              typographySlot="caption"
                              tone="secondary"
                            >
                              {t["com.myoxus.sidebar.hierarchy.folders"]()}
                            </MyoxusTitle>
                            <Badge>{number.format(page.children.length)}</Badge>
                          </Group>
                          <Stack>
                            {page.children.map((folder) => (
                              <NavLink
                                key={folder.id}
                                component={WorkbenchLink}
                                to={overviewPath(folder.id)}
                                label={folder.name}
                                leftSection={<FolderIcon aria-hidden="true" />}
                                rightSection={
                                  <ChevronRightIcon aria-hidden="true" />
                                }
                              />
                            ))}
                          </Stack>
                        </Stack>
                      </Grid.Col>
                    ) : null}
                  </Grid>
                ) : null}
                <Divider />
                <Stack component="section" aria-label={t["Documents"]()}>
                  <Group>
                    <MyoxusTitle order={2}>{t["Documents"]()}</MyoxusTitle>
                    <Badge>{number.format(page.documentCount)}</Badge>
                  </Group>
                  {page.documents.length ? (
                    <WorkspaceOverviewRegister
                      page={page}
                      workspaceId={workspaceId}
                    />
                  ) : (
                    <EmptyState
                      media={
                        <ThemedImg
                          alt=""
                          fluid
                          lightSrc={getArtworkUrl("documents")}
                        />
                      }
                      title={t[
                        "com.myoxus.workspace-overview.documents.empty"
                      ]()}
                    />
                  )}
                  {page.documentCount > page.limit ? (
                    <ListPaginationBar
                      countPerPage={page.limit}
                      disabled={reading}
                      mode="pages"
                      onPageChange={(skip) => {
                        const next = new URLSearchParams(params);
                        if (skip) next.set("offset", String(skip));
                        else next.delete("offset");
                        setParams(next);
                      }}
                      pageNum={Math.floor(page.offset / page.limit)}
                      totalCount={page.documentCount}
                    />
                  ) : null}
                </Stack>
              </>
            )}
          </Stack>
        </PageContentRail>
      </ViewBody>
      {!isLocalWorkspace ? (
        <Modal
          open={editing}
          onOpenChange={setEditing}
          returnFocusRef={editButtonRef}
          title={t["com.myoxus.workspace-overview.modal.title"]()}
        >
          <Stack>
            <Textarea
              autoFocus
              data-autofocus
              aria-label={t[
                "com.myoxus.workspace-overview.description.heading"
              ]()}
              description={t[
                "com.myoxus.workspace-overview.modal.consequence"
              ]()}
              inputWrapperOrder={["description", "input", "error"]}
              error={
                overLimit
                  ? t["com.myoxus.workspace-overview.modal.limit"]({
                      max: MAX_WORKSPACE_DESCRIPTION_CODEPOINTS.toString(),
                    })
                  : undefined
              }
              disabled={saving}
              minRows={8}
              value={draft}
              onChange={setDraft}
            />
            <MyoxusText
              aria-live="polite"
              typographySlot="caption"
              tone="secondary"
            >
              {t["com.myoxus.workspace-overview.modal.counter"]({
                count: count.toString(),
                max: MAX_WORKSPACE_DESCRIPTION_CODEPOINTS.toString(),
              })}
            </MyoxusText>
            <Group justify="flex-end">
              <Button
                disabled={saving}
                variant="secondary"
                onClick={() => setEditing(false)}
              >
                {t["Cancel"]()}
              </Button>
              <Button
                disabled={overLimit || saving}
                loading={saving}
                onClick={save}
              >
                {t["Save"]()}
              </Button>
            </Group>
          </Stack>
        </Modal>
      ) : null}
    </>
  );
};

export const Component = WorkspaceOverview;
