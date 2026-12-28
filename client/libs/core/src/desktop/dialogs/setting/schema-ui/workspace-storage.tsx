// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { isUnusedBlobsNotCurrentError } from "@myoxus/core/modules/blob-management/entity/unused-blobs";
import { BlobManagementService } from "@myoxus/core/modules/blob-management/services";
import { DesktopApiService } from "@myoxus/core/modules/desktop-api";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { formatLocalizedByteSize } from "@myoxus/core/modules/quota/utils/quota-display";
import { exportWorkspaceLabels } from "@myoxus/core/modules/tag/export";
import {
  type Workspace,
  WorkspaceService,
} from "@myoxus/core/modules/workspace";
import { canUseLocalWorkspaces } from "@myoxus/core/modules/workspace/local-workspace-capability";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import { ExportIcon } from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { type ListedBlobRecord, universalId } from "@myoxus/storage";
import { track } from "@myoxus/track";
import {
  Button,
  Checkbox,
  downloadBlob,
  Group,
  MediaPreviewFrame,
  MediaPreviewIcon,
  MediaPreviewImage,
  MyoxusText,
  notify,
  Pagination,
  SettingsControlEmpty,
  SettingsListItemMeta,
  SettingsListItemTitle,
  SettingsNotice,
  SettingsPage,
  SettingsSection,
  SettingsToolbar,
  SimpleGrid,
  Skeleton,
  Stack,
  SurfaceListItem,
  SurfaceListItemFrame,
  useConfirmModal,
  useDisposable,
} from "@myoxus/ui-facade";
import { getAttachmentFileIconRC } from "@virgultum/editor/components/icons";
import {
  type MouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  SchemaSettingsSection,
  type SettingFieldDescriptor,
} from "./schema-renderer";
import { WorkspaceStorageMeter } from "./storage-meter";
import { EnableCloudPanel } from "./workspace-preferences";

const PAGE_SIZE = 9;
const UNUSED_BLOBS_UI_TIMEOUT_MS = 10_000;
const EMPTY_BLOBS: ListedBlobRecord[] = [];

/** Downloads opaque Obsidian vault ZIP bytes from the workspace export endpoint. */
export async function requestObsidianVault(
  workspaceId: string,
  fetcher: typeof fetch = fetch,
): Promise<Blob> {
  const endpoint = `/api/workspaces/${encodeURIComponent(workspaceId)}/export/obsidian-vault`;
  const res = await fetcher(endpoint, { credentials: "include" });
  if (!res.ok) throw new Error(`Vault export failed (${res.status})`);
  return res.blob();
}

function saveBlobToDisk(payload: Blob, filename: string) {
  downloadBlob(payload, filename);
}

/** Workspace technical storage quota indicator over `WorkspaceStorageMeter`. */
export const StorageProgress = () => <WorkspaceStorageMeter />;
export const WorkspaceQuotaPanel = () => <StorageProgress />;

function BlobPreview({ blobRecord }: { blobRecord: ListedBlobRecord }) {
  const i18n = useI18n();
  const unusedBlobs = useService(BlobManagementService).unusedBlobs;
  const { data: hydrated } = useDisposable(
    (abortSignal) => unusedBlobs.hydrateBlob(blobRecord, abortSignal),
    [blobRecord, unusedBlobs],
  );
  const isImage = Boolean(hydrated?.mime?.startsWith("image/") && hydrated.url);
  const FileIcon = useMemo(
    () => getAttachmentFileIconRC(hydrated?.type || blobRecord.mime || ""),
    [blobRecord.mime, hydrated?.type],
  );

  return (
    <Stack gap="xs" w="100%">
      <MediaPreviewFrame
        aspectRatio="16 / 10"
        fit={isImage ? "cover" : "contain"}
      >
        {isImage && hydrated?.url ? (
          <MediaPreviewImage src={hydrated.url} alt={blobRecord.key} />
        ) : (
          <MediaPreviewIcon>
            <FileIcon />
          </MediaPreviewIcon>
        )}
      </MediaPreviewFrame>
      <Stack gap="2xs" miw={0}>
        <SettingsListItemTitle truncate>{blobRecord.key}</SettingsListItemTitle>
        <SettingsListItemMeta>
          {hydrated?.type ? `${hydrated.type} · ` : ""}
          {formatLocalizedByteSize(blobRecord.size, i18n.language)}
        </SettingsListItemMeta>
      </Stack>
    </Stack>
  );
}

/** Paginated unused-blob inspector with thumbnails, range/cross-page selection, and permanent deletion. */
export function BlobManagementPanel() {
  const i18n = useI18n();
  const unused = useService(BlobManagementService).unusedBlobs;
  const { openConfirmModal } = useConfirmModal();
  const records = useLiveData(unused.unusedBlobs$) ?? EMPTY_BLOBS;
  const totalCount = useLiveData(unused.total$) ?? 0;
  const isLoading = useLiveData(unused.isLoading$);
  const loadError = useLiveData(unused.loadError$);

  const panelRef = useRef<HTMLDivElement>(null);
  const [pageNum, setPageNum] = useState(0);
  const [selectedBlobs, setSelectedBlobs] = useState<ListedBlobRecord[]>([]);
  const [selectionAnchor, setSelectionAnchor] = useState<string | null>(null);
  const [scanTimedOut, setScanTimedOut] = useState(false);
  const [retryNonce, setRetryNonce] = useState(0);

  useEffect(() => {
    unused.revalidate({
      offset: pageNum * PAGE_SIZE,
      first: PAGE_SIZE,
    });
  }, [pageNum, unused]);

  useEffect(() => {
    setPageNum((prev) =>
      Math.min(prev, Math.max(0, Math.ceil(totalCount / PAGE_SIZE) - 1)),
    );
  }, [totalCount]);

  useEffect(() => {
    if (!isLoading) {
      setScanTimedOut(false);
      return;
    }
    const timer = window.setTimeout(
      () => setScanTimedOut(true),
      UNUSED_BLOBS_UI_TIMEOUT_MS,
    );
    return () => window.clearTimeout(timer);
  }, [isLoading, pageNum, retryNonce]);

  useEffect(() => {
    if (selectedBlobs.length === 0) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest('[role="dialog"]')) return;
      if (panelRef.current && event.composedPath().includes(panelRef.current)) {
        return;
      }
      setSelectedBlobs([]);
      setSelectionAnchor(null);
    };
    window.addEventListener("pointerdown", onPointerDown);
    return () => window.removeEventListener("pointerdown", onPointerDown);
  }, [selectedBlobs.length]);

  const isSelected = useCallback(
    (key: string) => selectedBlobs.some((b) => b.key === key),
    [selectedBlobs],
  );

  const toggleBlob = useCallback((blob: ListedBlobRecord, checked: boolean) => {
    setSelectedBlobs((prev) => {
      if (checked) {
        return prev.some((b) => b.key === blob.key) ? prev : [...prev, blob];
      }
      return prev.filter((b) => b.key !== blob.key);
    });
    setSelectionAnchor(blob.key);
  }, []);

  const handleCardClick = useCallback(
    (event: MouseEvent, blob: ListedBlobRecord) => {
      if (event.shiftKey && selectionAnchor) {
        const anchorIndex = records.findIndex((r) => r.key === selectionAnchor);
        const targetIndex = records.findIndex((r) => r.key === blob.key);
        if (anchorIndex >= 0 && targetIndex >= 0) {
          const [start, end] =
            anchorIndex <= targetIndex
              ? [anchorIndex, targetIndex]
              : [targetIndex, anchorIndex];
          const range = records.slice(start, end + 1);
          setSelectedBlobs((prev) => {
            const byKey = new Map(prev.map((b) => [b.key, b]));
            for (const item of range) byKey.set(item.key, item);
            return [...byKey.values()];
          });
          return;
        }
      }
      const currentlySelected = isSelected(blob.key);
      if (event.metaKey || event.ctrlKey) {
        toggleBlob(blob, !currentlySelected);
      } else {
        toggleBlob(blob, !currentlySelected);
      }
    },
    [isSelected, records, selectionAnchor, toggleBlob],
  );

  const allCurrentPageSelected =
    records.length > 0 && records.every((item) => isSelected(item.key));

  const toggleAllVisible = useCallback(() => {
    setSelectedBlobs((prev) => {
      if (allCurrentPageSelected) {
        const currentKeys = new Set(records.map((item) => item.key));
        return prev.filter((item) => !currentKeys.has(item.key));
      }
      const byKey = new Map(prev.map((item) => [item.key, item]));
      for (const item of records) byKey.set(item.key, item);
      return [...byKey.values()];
    });
  }, [allCurrentPageSelected, records]);

  const handleDeleteSelected = useCallback(() => {
    const targets = [...selectedBlobs];
    if (targets.length === 0) return;
    openConfirmModal({
      title:
        i18n[
          "com.myoxus.settings.workspace.storage.unused-blobs.delete.title"
        ](),
      description:
        i18n[
          "com.myoxus.settings.workspace.storage.unused-blobs.delete.warning"
        ](),
      confirmText: i18n["Delete"](),
      cancelText: i18n["Cancel"](),
      confirmButtonOptions: { variant: "error" },
      onConfirm: async () => {
        try {
          for (const blob of targets) {
            await unused.deleteBlob(blob.key, true);
            setSelectedBlobs((prev) => prev.filter((b) => b.key !== blob.key));
          }
        } catch (err) {
          notify.error({ title: UserFriendlyError.fromAny(err).message });
        } finally {
          unused.revalidate({
            offset: pageNum * PAGE_SIZE,
            first: PAGE_SIZE,
          });
        }
      },
    });
  }, [i18n, openConfirmModal, pageNum, selectedBlobs, unused]);

  const handleRetry = useCallback(() => {
    setScanTimedOut(false);
    setRetryNonce((nonce) => nonce + 1);
    unused.revalidate({
      offset: pageNum * PAGE_SIZE,
      first: PAGE_SIZE,
    });
  }, [pageNum, unused]);

  const showLoadError = Boolean(loadError) || scanTimedOut;

  if (showLoadError) {
    const isFreshnessFence = isUnusedBlobsNotCurrentError(loadError);
    return (
      <SettingsNotice
        data-testid={
          isFreshnessFence
            ? "workspace-storage-unused-blobs-not-current"
            : "workspace-storage-unused-blobs-error"
        }
        role={isFreshnessFence ? "status" : "alert"}
        tone={isFreshnessFence ? "warning" : "error"}
      >
        <Stack gap="sm">
          <MyoxusText typographySlot="body-small">
            {isFreshnessFence
              ? i18n[
                  "com.myoxus.settings.workspace.storage.unused-blobs.not-current"
                ]()
              : loadError
                ? UserFriendlyError.fromAny(loadError).message
                : i18n["com.myoxus.settings.common.load-error"]()}
          </MyoxusText>
          <SettingsToolbar justify="flex-start">
            <Button
              data-testid="workspace-storage-unused-blobs-retry"
              onClick={handleRetry}
              variant="secondary"
            >
              {i18n["com.myoxus.error.retry"]()}
            </Button>
          </SettingsToolbar>
        </Stack>
      </SettingsNotice>
    );
  }

  if (isLoading && records.length === 0) {
    return (
      <SimpleGrid
        cols={{ base: 1, sm: 2, md: 3 }}
        data-testid="workspace-storage-unused-blobs-loading"
      >
        <Skeleton height="10rem" />
        <Skeleton height="10rem" />
        <Skeleton height="10rem" />
      </SimpleGrid>
    );
  }

  if (records.length === 0) {
    return (
      <SettingsControlEmpty data-testid="workspace-storage-unused-blobs-empty">
        {i18n["com.myoxus.settings.workspace.storage.unused-blobs.empty"]()}
      </SettingsControlEmpty>
    );
  }

  return (
    <Stack gap="sm" ref={panelRef}>
      <Group justify="space-between" align="center">
        <Checkbox
          checked={allCurrentPageSelected}
          label={i18n["com.myoxus.keyboardShortcuts.selectAll"]()}
          onChange={toggleAllVisible}
        />
        {selectedBlobs.length > 0 ? (
          <Group gap="xs">
            <MyoxusText typographySlot="caption" tone="secondary">
              {i18n[
                "com.myoxus.settings.workspace.storage.unused-blobs.selected"
              ]()}{" "}
              ({selectedBlobs.length})
            </MyoxusText>
            <Button
              variant="error"
              size="compact"
              onClick={handleDeleteSelected}
            >
              {i18n["Delete"]()}
            </Button>
          </Group>
        ) : null}
      </Group>

      <SurfaceListItemFrame data-testid="workspace-storage-unused-blobs-grid">
        <SimpleGrid cols={{ base: 1, sm: 2, md: 3 }}>
          {records.map((entry) => {
            const selected = isSelected(entry.key);
            return (
              <SurfaceListItem
                key={entry.key}
                appearance="card"
                component="div"
                density="compact"
                interactive
                layout="column"
                role="button"
                selected={selected}
                tabIndex={0}
                data-testid="blob-preview-card"
                onClick={(event) => handleCardClick(event, entry)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    toggleBlob(entry, !selected);
                  }
                }}
              >
                <Group justify="flex-end" w="100%">
                  <Checkbox
                    aria-label={entry.key}
                    checked={selected}
                    onClick={(event) => event.stopPropagation()}
                    onChange={(_event, checked) => toggleBlob(entry, checked)}
                  />
                </Group>
                <BlobPreview blobRecord={entry} />
              </SurfaceListItem>
            );
          })}
        </SimpleGrid>
      </SurfaceListItemFrame>

      {totalCount > PAGE_SIZE ? (
        <Pagination
          totalCount={totalCount}
          countPerPage={PAGE_SIZE}
          pageNum={pageNum}
          onPageChange={(_skip, next) => setPageNum(next)}
        />
      ) : null}
    </Stack>
  );
}

/** Workspace export controls (server Obsidian vault ZIP + native Electron backups). */
export function DesktopExportPanel({ workspace }: { workspace: Workspace }) {
  const i18n = useI18n();
  const desktopApi = useServiceOptional(DesktopApiService);
  const workspaceDialogs = useServiceOptional(WorkspaceDialogService);
  const [vaultBusy, setVaultBusy] = useState(false);
  const [fullSyncing, setFullSyncing] = useState(false);
  const [fullSynced, setFullSynced] = useState(workspace.flavour === "local");
  const [exporting, setExporting] = useState(false);

  const exportObsidian = useAsyncCallback(async () => {
    setVaultBusy(true);
    try {
      const archive = await requestObsidianVault(workspace.id);
      saveBlobToDisk(
        archive,
        `${workspace.name$.value || workspace.id}-obsidian.zip`,
      );
      notify.success({ title: i18n["Export success"]() });
    } catch (err) {
      notify.error({
        title: i18n["Export failed"](),
        message:
          err instanceof Error
            ? err.message
            : i18n["com.myoxus.export.error.message"](),
      });
    } finally {
      setVaultBusy(false);
    }
  }, [i18n, workspace]);

  const fullSync = useAsyncCallback(async () => {
    setFullSyncing(true);
    try {
      await workspace.engine.blob.fullDownload();
      await workspace.engine.doc.waitForSynced();
      setFullSynced(true);
    } catch (err) {
      notify.error({
        title: i18n["Export failed"](),
        message: UserFriendlyError.fromAny(err).message,
      });
    } finally {
      setFullSyncing(false);
    }
  }, [i18n, workspace]);

  const onExport = useAsyncCallback(async () => {
    setExporting(true);
    try {
      track.$.settingsPanel.workspace.export({ type: "workspace" });
      const labels = await exportWorkspaceLabels(
        workspace,
        Array.from(workspace.docCollection.docs.keys()),
      );
      const result = await desktopApi?.handler?.dialog.saveDBFileAs(
        universalId({
          peer: workspace.flavour,
          type: "workspace",
          id: workspace.id,
        }),
        workspace.name$.getValue() ?? "db",
        labels,
      );
      if (!result) {
        throw new Error("Desktop export is unavailable");
      }
      if (result.error) {
        throw new Error(result.error);
      }
      if (!result.canceled) {
        notify.success({ title: i18n["Export success"]() });
      }
    } catch (err) {
      notify.error({
        title: i18n["Export failed"](),
        message: UserFriendlyError.fromAny(err).message,
      });
    } finally {
      setExporting(false);
    }
  }, [desktopApi, i18n, workspace]);

  const fields: SettingFieldDescriptor[] = [
    ...(workspace.flavour !== "local"
      ? [
          ...(workspaceDialogs
            ? [
                {
                  kind: "action" as const,
                  id: "export-okf-bundle",
                  label: i18n["com.myoxus.okf-bundle.export.title"](),
                  description:
                    i18n["com.myoxus.okf-bundle.export.description"](),
                  control: (
                    <Button
                      data-testid="export-okf-bundle"
                      prefix={<ExportIcon />}
                      onClick={() =>
                        workspaceDialogs.open("okf-bundle-export", {
                          allowScopeSelection: true,
                        })
                      }
                    >
                      {i18n["com.myoxus.okf-bundle.export.action"]()}
                    </Button>
                  ),
                },
              ]
            : []),
          {
            kind: "action" as const,
            id: "export-obsidian",
            label: i18n["com.myoxus.workspace-export.obsidian.title"](),
            description:
              i18n["com.myoxus.workspace-export.obsidian.description"](),
            control: (
              <Button
                data-testid="export-obsidian-vault"
                prefix={<ExportIcon />}
                loading={vaultBusy}
                disabled={vaultBusy}
                onClick={exportObsidian}
              >
                {i18n["Export"]()}
              </Button>
            ),
          },
        ]
      : []),
    ...(BUILD_CONFIG.isElectron && desktopApi
      ? [
          ...(workspace.flavour !== "local" && !fullSynced
            ? [
                {
                  kind: "action" as const,
                  id: "export-full-sync",
                  label: i18n["Full Backup"](),
                  description: i18n["Full Backup Description"](),
                  control: (
                    <Button
                      data-testid="export-myoxus-full-sync"
                      loading={fullSyncing}
                      disabled={fullSyncing || exporting}
                      onClick={fullSync}
                    >
                      {i18n["Full Backup"]()}
                    </Button>
                  ),
                },
              ]
            : []),
          {
            kind: "action" as const,
            id: "export-desktop-backup",
            label: i18n["Quick Export"](),
            description: i18n["Quick Export Description"](),
            control: (
              <Button
                data-testid="export-myoxus-backup"
                prefix={<ExportIcon />}
                loading={exporting}
                disabled={exporting || fullSyncing}
                onClick={onExport}
              >
                {i18n["Export"]()}
              </Button>
            ),
          },
        ]
      : []),
  ];

  if (fields.length === 0) return null;

  return (
    <SchemaSettingsSection
      section={{
        id: "workspace-export-section",
        title: i18n["Export"](),
        fields,
      }}
    />
  );
}

/** Cleanroom Workspace Storage Settings page combining quota, unused blobs, and exports. */
export function WorkspaceSettingStorage({
  onCloseSetting,
}: {
  onCloseSetting?: () => void;
}) {
  const i18n = useI18n();
  const ws = useService(WorkspaceService).workspace;
  const isServer = ws.flavour !== "local";

  return (
    <SettingsPage
      title={i18n["Storage"]()}
      subtitle={i18n["com.myoxus.settings.workspace.storage.subtitle"]()}
    >
      {isServer ? (
        <>
          <SettingsSection title={i18n["com.myoxus.workspace.storage"]()}>
            <WorkspaceQuotaPanel />
          </SettingsSection>

          <SettingsSection
            title={i18n["com.myoxus.settings.workspace.storage.unused-blobs"]()}
          >
            <BlobManagementPanel />
          </SettingsSection>

          <DesktopExportPanel workspace={ws} />
        </>
      ) : (
        <>
          {canUseLocalWorkspaces() ? (
            <SettingsSection title={i18n["Enable Myoxus Cloud"]()}>
              <EnableCloudPanel onCloseSetting={onCloseSetting} />
            </SettingsSection>
          ) : null}
          {BUILD_CONFIG.isElectron ? (
            <DesktopExportPanel workspace={ws} />
          ) : null}
        </>
      )}
    </SettingsPage>
  );
}
