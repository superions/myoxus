// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useEnableServer } from "@myoxus/core/components/hooks/myoxus/use-enable-server";
import {
  RouteLogic,
  useNavigateHelper,
} from "@myoxus/core/components/hooks/use-navigate-helper";
import { useWorkspaceInfo } from "@myoxus/core/components/hooks/use-workspace-info";
import { Upload } from "@myoxus/core/components/pure/file-upload";
import { WorkspaceAvatar } from "@myoxus/core/components/workspace-avatar";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { WorkspacePermissionService } from "@myoxus/core/modules/permissions";
import {
  UserPreferencesService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import {
  AssistancePreference,
  LocalAssistancePreference,
} from "@myoxus/core/modules/server/views/assistance-preference";
import { WorkspaceShareSettingService } from "@myoxus/core/modules/share-setting";
import { GlobalState } from "@myoxus/core/modules/storage";
import {
  formatTemplateDisplayTitle,
  type TemplateCategoryFilter,
  TemplateDocService,
} from "@myoxus/core/modules/template-doc";
import { TemplateApplicationService } from "@myoxus/core/modules/template-doc/services/template-application";
import { TemplateListMenu } from "@myoxus/core/modules/template-doc/view/template-list-menu";
import {
  WorkspaceService,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { canUseLocalWorkspaces } from "@myoxus/core/modules/workspace/local-workspace-capability";
import { validateAndReduceImage } from "@myoxus/core/utils/reduce-image";
import { UNTITLED_WORKSPACE_NAME } from "@myoxus/env/constant";
import { UserFriendlyError } from "@myoxus/error";
import { Trans, useI18n } from "@myoxus/i18n";
import { CameraIcon, DeleteIcon } from "@myoxus/icons/react";
import {
  FrameworkScope,
  LiveData,
  useLiveData,
  useService,
} from "@myoxus/infra";
import {
  Badge,
  BadgeList,
  BadgeListItem,
  Button,
  ConfirmModal,
  Group,
  Input,
  MenuItem,
  MenuSeparator,
  MenuTrigger,
  MyoxusText,
  notify,
  SettingsPage,
  SettingsRow,
  SettingsSection,
  Stack,
  useForm,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useState } from "react";
import { map } from "rxjs";

import { SchemaSettingsSection } from "./schema-renderer";

const GENERIC_SERVER_NAMES = new Set([
  "myoxus cloud",
  "myoxus server",
  "myoxus standalone",
]);

const SKIP_ONBOARDING_CATEGORY: TemplateCategoryFilter = {
  exclude: ["onboarding"],
};

/** Resolves a concise human-readable server label without falling back to static marketing copy. */
export function getWorkspaceServerDisplayName({
  serverName,
  baseUrl,
  fallback,
}: {
  serverName?: string | null;
  baseUrl?: string | null;
  fallback: string;
}): string {
  const cleanedName = serverName?.trim();
  if (cleanedName && !GENERIC_SERVER_NAMES.has(cleanedName.toLowerCase())) {
    return cleanedName;
  }
  const cleanedUrl = baseUrl?.trim();
  return cleanedUrl || fallback;
}

export interface PublishPanelProps {
  onCloseSetting?: () => void;
  onEnableCloud?: () => void;
}

/** Local-only prompt allowing native Electron clients to promote a local workspace to server sync. */
export function EnableCloudPanel({
  onCloseSetting,
  onEnableCloud,
}: PublishPanelProps) {
  const i18n = useI18n();
  const ws = useService(WorkspaceService).workspace;
  const migrateWorkspaceToServer = useEnableServer();
  const wsName = useLiveData(ws.name$) || UNTITLED_WORKSPACE_NAME;

  if (!canUseLocalWorkspaces() || ws.flavour !== "local") return null;

  return (
    <SettingsRow
      name={i18n["Workspace saved locally"]({ name: wsName })}
      desc={i18n["Enable cloud hint"]()}
    >
      <Button
        variant="primary"
        data-testid="publish-enable-myoxus-cloud-button"
        onClick={() => {
          migrateWorkspaceToServer(ws, {
            onSuccess: () => {
              onCloseSetting?.();
              onEnableCloud?.();
            },
          });
        }}
      >
        {i18n["Enable Myoxus Cloud"]()}
      </Button>
    </SettingsRow>
  );
}

/** Descriptive status badges showing the workspace storage backend and role scope. */
export function LabelsPanel() {
  const i18n = useI18n();
  const ws = useService(WorkspaceService).workspace;
  const serverSvc = useService(WorkspaceServerService);
  const perm = useService(WorkspacePermissionService).permission;

  const server = serverSvc.server;
  const serverConfig = useLiveData(server?.config$);
  const isOwner = useLiveData(perm.isOwner$);
  const isShared = useLiveData(perm.isShared$);

  useEffect(() => {
    perm.revalidate();
  }, [perm]);

  const serverDisplayName = getWorkspaceServerDisplayName({
    serverName: serverConfig?.serverName,
    baseUrl: server?.baseUrl,
    fallback: i18n["com.myoxus.settings.workspace.state.self-hosted"](),
  });

  const tags: Array<{ label: string; tone: "info" | "warning" }> =
    ws.flavour === "local"
      ? [
          {
            label: i18n["com.myoxus.settings.workspace.state.local"](),
            tone: "warning",
          },
        ]
      : [
          { label: serverDisplayName, tone: "info" },
          ...(isShared
            ? [
                {
                  label: i18n["com.myoxus.workspace.type.shared"](),
                  tone: "info" as const,
                },
              ]
            : isOwner === false
              ? [
                  {
                    label: i18n["com.myoxus.settings.workspace.state.joined"](),
                    tone: "warning" as const,
                  },
                ]
              : []),
        ];

  return (
    <BadgeList>
      {tags.map((item) => (
        <BadgeListItem key={item.label}>
          <Badge tone={item.tone}>{item.label}</Badge>
        </BadgeListItem>
      ))}
    </BadgeList>
  );
}

/** Workspace avatar and display-name editor backed by Mantine `useForm`. */
export function ProfilePanel() {
  const i18n = useI18n();
  const ws = useService(WorkspaceService).workspace;
  const wsList = useService(WorkspacesService);
  const perm = useService(WorkspacePermissionService).permission;

  const currentName = useLiveData(ws.name$) ?? UNTITLED_WORKSPACE_NAME;
  const isOwner = useLiveData(perm.isOwner$);
  const canUpdateWorkspaceSettings = useGuard("Workspace_Settings_Update");
  const workspaceIsReady = useLiveData(
    useMemo(
      () =>
        LiveData.from(
          ws.engine.doc.docState$(ws.id).pipe(map((state) => state.ready)),
          false,
        ),
      [ws],
    ),
  );
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    perm.revalidate();
  }, [perm]);

  const form = useForm({ initialValues: { title: currentName } });
  useEffect(() => {
    form.setFieldValue("title", currentName);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentName]);

  const canAdjustAvatar = Boolean(
    workspaceIsReady && (ws.flavour === "local" || isOwner),
  );
  const canEditName = Boolean(
    ws.flavour === "local" || canUpdateWorkspaceSettings,
  );

  const candidate = form.values.title.trim();
  const dirty = Boolean(
    candidate && (candidate !== currentName || ws.meta.name !== currentName),
  );

  const persistName = useAsyncCallback(async () => {
    if (!canEditName || !dirty || saving) return;
    setSaving(true);
    try {
      await wsList.updateWorkspaceName(ws, candidate);
      notify.success({ title: i18n["Update workspace name success"]() });
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setSaving(false);
    }
  }, [canEditName, candidate, dirty, i18n, saving, ws, wsList]);

  const uploadAvatar = useAsyncCallback(
    async (file: File) => {
      try {
        const reducedFile = await validateAndReduceImage(file);
        const blobId = await ws.docCollection.blobSync.set(reducedFile);
        ws.setAvatar(blobId);
        notify.success({
          title:
            i18n[
              "com.myoxus.settings.workspace.profile.avatar.upload-success"
            ](),
        });
      } catch (err) {
        notify.error({
          title:
            i18n[
              "com.myoxus.settings.workspace.profile.avatar.upload-failed"
            ](),
          message: UserFriendlyError.fromAny(err).message,
        });
      }
    },
    [i18n, ws],
  );

  const removeAvatar = useCallback(() => {
    ws.setAvatar("");
  }, [ws]);

  return (
    <SettingsRow name={i18n["Workspace Name"]()}>
      <Group gap="sm" align="center" wrap="nowrap">
        <Upload
          accept="image/gif,image/jpeg,image/jpg,image/png,image/svg"
          disabled={!canAdjustAvatar}
          fileChange={uploadAvatar}
          data-testid="upload-avatar"
        >
          <WorkspaceAvatar
            meta={ws.meta}
            size="lg"
            name={currentName}
            colorfulFallback
            hoverIcon={canAdjustAvatar ? <CameraIcon /> : undefined}
            onRemove={canAdjustAvatar ? removeAvatar : undefined}
            avatarTooltipOptions={
              canAdjustAvatar
                ? { content: i18n["Click to replace photo"]() }
                : undefined
            }
            removeTooltipOptions={
              canAdjustAvatar ? { content: i18n["Remove photo"]() } : undefined
            }
            data-testid="workspace-setting-avatar"
            removeButtonProps={{
              "data-testid": "workspace-setting-remove-avatar-button",
            }}
          />
        </Upload>
        <Input
          data-testid="workspace-name-input"
          aria-label={i18n["Workspace Name"]()}
          value={form.values.title}
          disabled={!canEditName}
          maxLength={64}
          onChange={(next) => form.setFieldValue("title", next)}
          onEnter={persistName}
        />
        {canEditName && dirty ? (
          <Button
            variant="primary"
            loading={saving}
            data-testid="save-workspace-name"
            onClick={persistName}
          >
            {i18n["com.myoxus.editCollection.save"]()}
          </Button>
        ) : null}
      </Group>
    </SettingsRow>
  );
}

/** Public-access, URL preview, and sharing toggles backed by `WorkspaceShareSettingService`. */
export function Sharing() {
  const i18n = useI18n();
  const canUpdateWorkspaceSettings = useGuard("Workspace_Settings_Update");
  const share = useService(WorkspaceShareSettingService).sharePreview;
  const isPublic = useLiveData(share.public$);
  const deliveryEnabled = useLiveData(share.publicDeliveryEnabled$);
  const selectedCount = useLiveData(share.publicDocumentSelectionCount$) ?? 0;
  const enableUrlPreview = useLiveData(share.enableUrlPreview$);
  const enableSharing = useLiveData(share.enableSharing$);
  const loading = Boolean(useLiveData(share.isLoading$));
  const error = useLiveData(share.error$);

  const [dialogOpen, setDialogOpen] = useState(false);
  const [busy, setBusy] = useState(false);

  const togglePublic = useAsyncCallback(async () => {
    setBusy(true);
    try {
      await share.setPublic(!isPublic);
      setDialogOpen(false);
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setBusy(false);
    }
  }, [isPublic, share]);

  if (!canUpdateWorkspaceSettings) return null;

  const publicDisabled =
    loading ||
    error !== null ||
    (isPublic !== true && (deliveryEnabled !== true || enableSharing !== true));

  return (
    <>
      <SchemaSettingsSection
        section={{
          id: "sharing-fields",
          title: i18n["com.myoxus.settings.workspace.sharing.title"](),
          fields: [
            {
              kind: "switch",
              id: "workspace-public",
              label:
                i18n[
                  "com.myoxus.settings.workspace.sharing.workspace-public.title"
                ](),
              description:
                deliveryEnabled === false
                  ? i18n[
                      "com.myoxus.settings.workspace.sharing.workspace-public.server-disabled"
                    ]()
                  : i18n[
                      "com.myoxus.settings.workspace.sharing.workspace-public.description"
                    ](),
              checked: isPublic ?? false,
              disabled: publicDisabled,
              onChange: () => setDialogOpen(true),
            },
            {
              kind: "switch",
              id: "workspace-url-preview",
              label:
                i18n[
                  "com.myoxus.settings.workspace.sharing.url-preview.title"
                ](),
              description:
                i18n[
                  "com.myoxus.settings.workspace.sharing.url-preview.description"
                ](),
              checked: Boolean(enableUrlPreview),
              disabled: loading,
              onChange: (checked) => {
                void share.setEnableUrlPreview(checked).catch((err) => {
                  notify.error({
                    title: UserFriendlyError.fromAny(err).message,
                  });
                });
              },
            },
            {
              kind: "switch",
              id: "workspace-sharing-enabled",
              label:
                i18n[
                  "com.myoxus.settings.workspace.sharing.workspace-sharing.title"
                ](),
              description:
                i18n[
                  "com.myoxus.settings.workspace.sharing.workspace-sharing.description"
                ](),
              checked: enableSharing ?? true,
              disabled: loading,
              onChange: (checked) => {
                void share.setEnableSharing(checked).catch((err) => {
                  notify.error({
                    title: UserFriendlyError.fromAny(err).message,
                  });
                });
              },
            },
          ],
        }}
      />
      <ConfirmModal
        open={dialogOpen}
        title={
          isPublic
            ? i18n[
                "com.myoxus.settings.workspace.sharing.workspace-public.deactivate.title"
              ]()
            : i18n[
                "com.myoxus.settings.workspace.sharing.workspace-public.activate.title"
              ]()
        }
        description={
          isPublic
            ? i18n[
                "com.myoxus.settings.workspace.sharing.workspace-public.deactivate.description"
              ]()
            : i18n[
                "com.myoxus.settings.workspace.sharing.workspace-public.activate.description"
              ]({ count: String(selectedCount) })
        }
        confirmText={
          isPublic
            ? i18n[
                "com.myoxus.settings.workspace.sharing.workspace-public.deactivate.confirm"
              ]()
            : i18n[
                "com.myoxus.settings.workspace.sharing.workspace-public.activate.confirm"
              ]()
        }
        cancelText={i18n["com.myoxus.confirmModal.button.cancel"]()}
        confirmButtonOptions={{ loading: busy }}
        onConfirm={togglePublic}
        onCancel={() => setDialogOpen(false)}
      />
    </>
  );
}

export function SharingPanel() {
  const ws = useService(WorkspaceService).workspace;
  if (ws.flavour === "local") return null;
  return <Sharing />;
}

function TemplateSelector({
  current,
  onChange,
  testId,
}: {
  current?: string;
  onChange: (docId?: string) => void;
  testId: string;
}) {
  const i18n = useI18n();
  const docsService = useService(DocsService);
  const docDisplayService = useService(DocDisplayMetaService);
  const doc = useLiveData(current ? docsService.list.doc$(current) : null);
  const rawTitle = useLiveData(doc ? docDisplayService.title$(doc.id) : null);
  const title = rawTitle ? formatTemplateDisplayTitle(rawTitle) : "";

  return (
    <TemplateListMenu
      categoryFilter={SKIP_ONBOARDING_CATEGORY}
      contentOptions={{ align: "end" }}
      onSelect={(docId: string) => {
        const record = docsService.list.doc$(docId).value;
        const confirmed = record?.confirmedEditorKind$?.value;
        if (
          confirmed !== undefined
            ? confirmed !== "standard"
            : record?.editorKind$.value === "text_document"
        ) {
          return;
        }
        onChange(docId);
      }}
      suffixItems={
        current ? (
          <>
            <MenuSeparator />
            <MenuItem
              type="danger"
              prefixIcon={<DeleteIcon />}
              data-testid="template-doc-item-remove"
              onClick={() => onChange(undefined)}
            >
              {i18n["com.myoxus.settings.workspace.template.remove"]()}
            </MenuItem>
          </>
        ) : undefined
      }
    >
      <MenuTrigger data-testid={testId}>
        {title || i18n["com.myoxus.settings.workspace.template.keep-empty"]()}
      </MenuTrigger>
    </TemplateListMenu>
  );
}

/** Default journal & page template settings panel backed by `TemplateApplicationService`. */
export function TemplatePanel() {
  const i18n = useI18n();
  const setting = useService(TemplateDocService).setting;
  const application = useService(TemplateApplicationService);

  const journalTemplateDocId = useLiveData(setting.journalTemplateDocId$);
  const enablePageTemplate = Boolean(useLiveData(setting.enablePageTemplate$));
  const pageTemplateDocId = useLiveData(setting.pageTemplateDocId$);

  const updateJournalTemplate = useCallback(
    (docId?: string) => {
      void application.updateJournalDefault(docId);
    },
    [application],
  );

  const updatePageTemplate = useCallback(
    (docId?: string) => {
      void application.updatePageDefault(docId);
    },
    [application],
  );

  return (
    <SchemaSettingsSection
      section={{
        id: "workspace-template",
        title: i18n["com.myoxus.settings.workspace.template.title"](),
        fields: [
          {
            kind: "action",
            id: "journal-template-picker",
            label: i18n["com.myoxus.settings.workspace.template.journal"](),
            description:
              i18n["com.myoxus.template-input.journal-restriction"](),
            control: (
              <TemplateSelector
                testId="journal-template-selector"
                current={journalTemplateDocId}
                onChange={updateJournalTemplate}
              />
            ),
          },
          {
            kind: "switch",
            id: "enable-page-template",
            label: i18n["com.myoxus.settings.workspace.template.page"](),
            description:
              i18n["com.myoxus.settings.workspace.template.page-desc"](),
            checked: enablePageTemplate,
            testId: "page-template-switch",
            onChange: (next) => setting.togglePageTemplate(next),
          },
          ...(enablePageTemplate
            ? [
                {
                  kind: "action" as const,
                  id: "page-template-picker",
                  label:
                    i18n[
                      "com.myoxus.settings.workspace.template.page-select"
                    ](),
                  control: (
                    <TemplateSelector
                      testId="page-template-selector"
                      current={pageTemplateDocId}
                      onChange={updatePageTemplate}
                    />
                  ),
                },
              ]
            : []),
        ],
      }}
    />
  );
}

/** Destructive workspace deletion (owners) or leave-workspace (members) control. */
export function DeleteLeaveWorkspace({
  onCloseSetting,
}: {
  onCloseSetting: () => void;
}) {
  const i18n = useI18n();
  const ws = useService(WorkspaceService).workspace;
  const wsList = useService(WorkspacesService);
  const permSvc = useService(WorkspacePermissionService);
  const ctx = useService(GlobalContextService).globalContext;
  const { jumpToIndex, jumpToPage } = useNavigateHelper();

  const entries = useLiveData(wsList.list.workspaces$);
  const activeWsId = useLiveData(ctx.workspaceId.$);
  const isOwner = useLiveData(permSvc.permission.isOwner$);
  const wsName = useLiveData(ws.name$) || UNTITLED_WORKSPACE_NAME;

  const [open, setOpen] = useState(false);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    permSvc.permission.revalidate();
  }, [permSvc]);

  const ownerDelete = ws.flavour === "local" || isOwner === true;
  const allowDelete = !ownerDelete || typed === wsName;

  const execute = useAsyncCallback(async () => {
    if (!allowDelete || busy) return;
    setBusy(true);
    try {
      setOpen(false);
      onCloseSetting();
      if (activeWsId === ws.id) {
        const backWorkspace = entries.find((w) => w.id !== activeWsId);
        if (backWorkspace) {
          jumpToPage(backWorkspace.id, "home", RouteLogic.REPLACE);
        } else {
          jumpToIndex(RouteLogic.REPLACE);
        }
      }
      if (ownerDelete) {
        await wsList.deleteWorkspace(ws.meta);
      } else {
        await permSvc.leaveWorkspace();
      }
      notify.success({ title: i18n["Successfully deleted"]() });
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setBusy(false);
    }
  }, [
    activeWsId,
    allowDelete,
    busy,
    entries,
    i18n,
    jumpToIndex,
    jumpToPage,
    onCloseSetting,
    ownerDelete,
    permSvc,
    ws,
    wsList,
  ]);

  const title = ownerDelete
    ? i18n["com.myoxus.workspaceDelete.title"]()
    : i18n["com.myoxus.deleteLeaveWorkspace.leave"]();
  const rowDesc = ownerDelete
    ? i18n["com.myoxus.deleteLeaveWorkspace.description"]()
    : i18n["com.myoxus.deleteLeaveWorkspace.leaveDescription"]();

  return (
    <>
      <SettingsRow name={title} desc={rowDesc}>
        <Button
          variant="error"
          data-testid="delete-workspace-button"
          disabled={ws.flavour !== "local" && isOwner === null}
          onClick={() => {
            if (ws.flavour !== "local" && isOwner === null) return;
            setTyped("");
            setOpen(true);
          }}
        >
          {ownerDelete ? title : i18n["Leave"]()}
        </Button>
      </SettingsRow>
      {ownerDelete ? (
        <ConfirmModal
          open={open}
          title={`${i18n["com.myoxus.workspaceDelete.title"]()}?`}
          confirmText={i18n["com.myoxus.workspaceDelete.button.delete"]()}
          cancelText={i18n["com.myoxus.workspaceDelete.button.cancel"]()}
          confirmButtonOptions={{
            variant: "error",
            loading: busy,
            disabled: !allowDelete || busy,
            "data-testid": "delete-workspace-confirm-button",
          }}
          onConfirm={execute}
          onCancel={() => setOpen(false)}
        >
          <Stack gap="sm">
            <MyoxusText tone="secondary">
              <Trans
                i18nKey={
                  ws.flavour === "local"
                    ? "com.myoxus.workspaceDelete.description"
                    : "com.myoxus.workspaceDelete.description2"
                }
                values={{ workspace: wsName }}
                components={{ 1: <strong /> }}
              />
            </MyoxusText>
            <Input
              data-testid="delete-workspace-input"
              value={typed}
              placeholder={i18n["com.myoxus.workspaceDelete.placeholder"]()}
              onChange={setTyped}
            />
          </Stack>
        </ConfirmModal>
      ) : (
        <ConfirmModal
          open={open}
          title={i18n["com.myoxus.deleteLeaveWorkspace.leave"]()}
          description={i18n[
            "com.myoxus.deleteLeaveWorkspace.leaveDescription"
          ]()}
          confirmText={i18n["Leave"]()}
          cancelText={i18n["com.myoxus.confirmModal.button.cancel"]()}
          confirmButtonOptions={{ variant: "error", loading: busy }}
          onConfirm={execute}
          onCancel={() => setOpen(false)}
        />
      )}
    </>
  );
}

/** Cleanroom Workspace Preferences page uniting profile, labels, theme, assistance, sharing, templates, and danger zone. */
export function WorkspaceSettingDetail({
  onCloseSetting,
}: {
  onCloseSetting: () => void;
}) {
  const i18n = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const globalState = useService(GlobalState);
  const server = workspace.scope.get(WorkspaceServerService).server;
  const workspaceInfo = useWorkspaceInfo(workspace.meta);
  const name = workspaceInfo?.name || UNTITLED_WORKSPACE_NAME;

  const resetLocalSync = useAsyncCallback(async () => {
    try {
      await workspace.engine.doc.resetSync();
      notify.success({ title: i18n["com.myoxus.resetSyncStatus.button"]() });
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    }
  }, [i18n, workspace]);

  return (
    <FrameworkScope scope={server?.scope}>
      <SettingsPage
        title={i18n["Workspace Settings with name"]({ name })}
        subtitle={i18n["com.myoxus.settings.workspace.description"]()}
      >
        <SettingsSection title={i18n["Info"]()}>
          <LabelsPanel />
        </SettingsSection>

        <SchemaSettingsSection
          section={{
            id: "workspace-profile",
            title: i18n["Workspace Profile"](),
            fields: [
              { kind: "custom", id: "profile", render: () => <ProfilePanel /> },
              ...(workspace.flavour === "local" && canUseLocalWorkspaces()
                ? [
                    {
                      kind: "custom" as const,
                      id: "enable-cloud",
                      render: () => (
                        <EnableCloudPanel onCloseSetting={onCloseSetting} />
                      ),
                    },
                  ]
                : []),
            ],
          }}
        />

        {server && workspace.flavour !== "local" ? (
          <SettingsSection title={i18n["com.myoxus.assistance.title"]()}>
            <AssistancePreference
              service={server.scope.get(UserPreferencesService)}
              workspaceId={workspace.id}
              useModeLabel
            />
          </SettingsSection>
        ) : workspace.flavour === "local" && canUseLocalWorkspaces() ? (
          <SettingsSection title={i18n["com.myoxus.assistance.title"]()}>
            <LocalAssistancePreference
              state={globalState}
              workspaceId={workspace.id}
              useModeLabel
            />
          </SettingsSection>
        ) : null}

        <SharingPanel />
        <TemplatePanel />

        {canUseLocalWorkspaces() && (
          <SchemaSettingsSection
            section={{
              id: "workspace-sync",
              title: i18n["com.myoxus.resetSyncStatus.button"](),
              fields: [
                {
                  kind: "action",
                  id: "reset-sync",
                  label: i18n["com.myoxus.resetSyncStatus.button"](),
                  description: i18n["com.myoxus.resetSyncStatus.description"](),
                  control: (
                    <Button
                      data-testid="reset-sync-status"
                      onClick={resetLocalSync}
                    >
                      {i18n["com.myoxus.resetSyncStatus.button"]()}
                    </Button>
                  ),
                },
              ],
            }}
          />
        )}

        <SchemaSettingsSection
          section={{
            id: "workspace-danger",
            title: i18n["com.myoxus.workspaceDelete.title"](),
            fields: [
              {
                kind: "custom",
                id: "delete-leave",
                render: () => (
                  <DeleteLeaveWorkspace onCloseSetting={onCloseSetting} />
                ),
              },
            ],
          }}
        />
      </SettingsPage>
    </FrameworkScope>
  );
}
