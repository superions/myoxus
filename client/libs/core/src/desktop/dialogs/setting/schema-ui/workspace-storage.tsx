// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { BlobManagementService } from "@myoxus/core/modules/blob-management/services";
import { DesktopApiService } from "@myoxus/core/modules/desktop-api";
import {
  type Workspace,
  WorkspaceService,
} from "@myoxus/core/modules/workspace";
import { canUseLocalWorkspaces } from "@myoxus/core/modules/workspace/local-workspace-capability";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import {
  Button,
  Checkbox,
  ConfirmModal,
  Group,
  MyoxusText,
  notify,
  Pagination,
  Paper,
  SettingsControlEmpty,
  SettingsNotice,
  SettingsPage,
  SettingsSection,
  Skeleton,
  Stack,
} from "@myoxus/ui-facade";
import { formatByteSize } from "@virgultum/core/primitives/utils";
import { useEffect, useState } from "react";

import {
  SchemaSettingsSection,
  type SettingFieldDescriptor,
} from "./schema-renderer";
import { WorkspaceStorageMeter } from "./storage-meter";

const BLOBS_PER_PAGE = 12;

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
  const objectUrl = URL.createObjectURL(payload);
  const anchor = Object.assign(document.createElement("a"), {
    href: objectUrl,
    download: filename,
  });
  anchor.click();
  URL.revokeObjectURL(objectUrl);
}

/** Workspace technical storage quota indicator over `WorkspaceStorageMeter`. */
export const StorageProgress = () => <WorkspaceStorageMeter />;
export const WorkspaceQuotaPanel = () => <StorageProgress />;

/** Paginated unused-blob inspector and permanent deletion panel. */
export function BlobManagementPanel() {
  const i18n = useI18n();
  const unused = useService(BlobManagementService).unusedBlobs;
  const records = useLiveData(unused.unusedBlobs$) ?? [];
  const totalCount = useLiveData(unused.total$) ?? 0;
  const isLoading = useLiveData(unused.isLoading$);
  const loadError = useLiveData(unused.loadError$);

  const [pageIndex, setPageIndex] = useState(0);
  const [picked, setPicked] = useState<string[]>([]);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [removing, setRemoving] = useState(false);

  useEffect(() => {
    unused.revalidate({
      offset: pageIndex * BLOBS_PER_PAGE,
      first: BLOBS_PER_PAGE,
    });
  }, [pageIndex, unused]);

  const toggleItem = (blobKey: string) =>
    setPicked((curr) =>
      curr.includes(blobKey)
        ? curr.filter((k) => k !== blobKey)
        : [...curr, blobKey],
    );

  const toggleAllVisible = () =>
    setPicked((curr) =>
      curr.length === records.length ? [] : records.map((item) => item.key),
    );

  const purgeSelected = useAsyncCallback(async () => {
    if (!picked.length || removing) return;
    setRemoving(true);
    try {
      for (const blobKey of picked) {
        await unused.deleteBlob(blobKey, true);
      }
      setPicked([]);
      setConfirmOpen(false);
      unused.revalidate({
        offset: pageIndex * BLOBS_PER_PAGE,
        first: BLOBS_PER_PAGE,
      });
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setRemoving(false);
    }
  }, [pageIndex, picked, removing, unused]);

  if (loadError) {
    return (
      <SettingsNotice
        tone="error"
        data-testid="workspace-storage-unused-blobs-error"
        title={i18n["com.myoxus.settings.common.load-error"]()}
      >
        <MyoxusText>{UserFriendlyError.fromAny(loadError).message}</MyoxusText>
      </SettingsNotice>
    );
  }

  if (isLoading && records.length === 0) {
    return (
      <Stack gap="xs" data-testid="workspace-storage-unused-blobs-loading">
        <Skeleton height={48} />
        <Skeleton height={48} />
      </Stack>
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
    <Stack gap="sm">
      <Group justify="space-between" align="center">
        <Checkbox
          checked={picked.length > 0 && picked.length === records.length}
          label={i18n["com.myoxus.keyboardShortcuts.selectAll"]()}
          onChange={toggleAllVisible}
        />
        {picked.length > 0 ? (
          <Group gap="xs">
            <MyoxusText typographySlot="caption" tone="secondary">
              {i18n[
                "com.myoxus.settings.workspace.storage.unused-blobs.selected"
              ]()}{" "}
              ({picked.length})
            </MyoxusText>
            <Button
              variant="error"
              size="compact"
              onClick={() => setConfirmOpen(true)}
            >
              {i18n["Delete"]()}
            </Button>
          </Group>
        ) : null}
      </Group>

      <Stack gap="xs" data-testid="workspace-storage-unused-blobs-grid">
        {records.map((entry) => (
          <Paper
            key={entry.key}
            withBorder
            p="xs"
            radius="sm"
            data-testid="blob-preview-card"
          >
            <Group justify="space-between" align="center" wrap="nowrap">
              <Checkbox
                checked={picked.includes(entry.key)}
                label={entry.key}
                onChange={() => toggleItem(entry.key)}
              />
              <MyoxusText typographySlot="caption" tone="secondary">
                {formatByteSize(entry.size)}
              </MyoxusText>
            </Group>
          </Paper>
        ))}
      </Stack>

      {totalCount > BLOBS_PER_PAGE ? (
        <Pagination
          totalCount={totalCount}
          countPerPage={BLOBS_PER_PAGE}
          pageNum={pageIndex}
          onPageChange={(_skip, next) => setPageIndex(next)}
        />
      ) : null}

      <ConfirmModal
        open={confirmOpen}
        title={i18n[
          "com.myoxus.settings.workspace.storage.unused-blobs.delete.title"
        ]()}
        description={i18n[
          "com.myoxus.settings.workspace.storage.unused-blobs.delete.warning"
        ]()}
        confirmText={i18n["Delete"]()}
        cancelText={i18n["Cancel"]()}
        confirmButtonOptions={{ variant: "error", loading: removing }}
        onConfirm={purgeSelected}
        onCancel={() => setConfirmOpen(false)}
      />
    </Stack>
  );
}

/** Workspace export controls (server Obsidian vault ZIP + native Electron backups). */
export function DesktopExportPanel({ workspace }: { workspace: Workspace }) {
  const i18n = useI18n();
  const desktopApi = useServiceOptional(DesktopApiService);
  const [activeJob, setActiveJob] = useState<string | null>(null);

  const exportObsidian = useAsyncCallback(async () => {
    setActiveJob("vault");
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
      setActiveJob(null);
    }
  }, [i18n, workspace]);

  const exportDesktopDb = useAsyncCallback(
    async (fullSync: boolean) => {
      if (!desktopApi) return;
      setActiveJob(fullSync ? "full" : "quick");
      try {
        if (fullSync) await workspace.engine.doc.waitForSynced();
        const outcome = await desktopApi.handler.dialog.saveDBFileAs(
          workspace.id,
          workspace.name$.value ?? workspace.id,
        );
        if (outcome?.error) throw new Error(outcome.error);
        if (!outcome?.canceled) {
          notify.success({ title: i18n["Export success"]() });
        }
      } catch (err) {
        notify.error({
          title: i18n["Export failed"](),
          message: UserFriendlyError.fromAny(err).message,
        });
      } finally {
        setActiveJob(null);
      }
    },
    [desktopApi, i18n, workspace],
  );

  const fields: SettingFieldDescriptor[] = [
    ...(workspace.flavour !== "local"
      ? [
          {
            kind: "action" as const,
            id: "export-obsidian",
            label: i18n["com.myoxus.workspace-export.obsidian.title"](),
            description:
              i18n["com.myoxus.workspace-export.obsidian.description"](),
            control: (
              <Button
                data-testid="export-obsidian-vault"
                loading={activeJob === "vault"}
                disabled={activeJob !== null}
                onClick={exportObsidian}
              >
                {i18n["Export"]()}
              </Button>
            ),
          },
        ]
      : []),
    ...(desktopApi && canUseLocalWorkspaces()
      ? [
          {
            kind: "action" as const,
            id: "export-full",
            label: i18n["Full Backup"](),
            description: i18n["Full Backup Description"](),
            control: (
              <Button
                data-testid="export-myoxus-full-sync"
                loading={activeJob === "full"}
                disabled={activeJob !== null}
                onClick={() => exportDesktopDb(true)}
              >
                {i18n["Export"]()}
              </Button>
            ),
          },
          {
            kind: "action" as const,
            id: "export-quick",
            label: i18n["Quick Export"](),
            description: i18n["Quick Export Description"](),
            control: (
              <Button
                data-testid="export-myoxus-backup"
                loading={activeJob === "quick"}
                disabled={activeJob !== null}
                onClick={() => exportDesktopDb(false)}
              >
                {i18n["Export"]()}
              </Button>
            ),
          },
        ]
      : []),
  ];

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
export function WorkspaceSettingStorage() {
  const i18n = useI18n();
  const ws = useService(WorkspaceService).workspace;
  const isServer = ws.flavour !== "local";

  return (
    <SettingsPage
      title={i18n["Storage"]()}
      subtitle={i18n["com.myoxus.settings.workspace.storage.subtitle"]()}
    >
      {isServer ? (
        <SettingsSection title={i18n["com.myoxus.workspace.storage"]()}>
          <WorkspaceQuotaPanel />
        </SettingsSection>
      ) : null}

      <SettingsSection
        title={i18n["com.myoxus.settings.workspace.storage.unused-blobs"]()}
      >
        <BlobManagementPanel />
      </SettingsSection>

      {isServer || canUseLocalWorkspaces() ? (
        <DesktopExportPanel workspace={ws} />
      ) : null}
    </SettingsPage>
  );
}
