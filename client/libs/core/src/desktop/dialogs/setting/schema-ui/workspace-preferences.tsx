// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { Upload } from "@myoxus/core/components/pure/file-upload";
import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { WorkspacePermissionService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { WorkspaceShareSettingService } from "@myoxus/core/modules/share-setting";
import { TemplateDocService } from "@myoxus/core/modules/template-doc";
import { TemplateListMenu } from "@myoxus/core/modules/template-doc/view/template-list-menu";
import {
  WorkspaceService,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { canUseLocalWorkspaces } from "@myoxus/core/modules/workspace/local-workspace-capability";
import { validateAndReduceImage } from "@myoxus/core/utils/reduce-image";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import { CameraIcon, RemoveIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Avatar,
  Badge,
  Button,
  ConfirmModal,
  Group,
  Input,
  Menu,
  MenuItem,
  MenuTrigger,
  notify,
  SettingsPage,
  SettingsRow,
  SettingsSection,
  useForm,
} from "@myoxus/ui-facade";
import { useEffect, useState } from "react";

import { PersonalWorkspaceThemeSettings } from "../general-setting/appearance/personal-workspace-theme";
import { SchemaSettingsSection } from "./schema-renderer";

const GENERIC_SERVER_NAMES = new Set([
  "myoxus cloud",
  "myoxus server",
  "myoxus standalone",
]);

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
  onEnableCloud?: () => void;
}

/** Local-only prompt allowing native Electron clients to promote a local workspace to server sync. */
export function EnableCloudPanel({ onEnableCloud }: PublishPanelProps) {
  const i18n = useI18n();
  const ws = useService(WorkspaceService).workspace;
  const dialogHub = useService(GlobalDialogService);
  const wsName = useLiveData(ws.name$) ?? "";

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
          dialogHub.open("enable-cloud", { workspaceId: ws.id });
          onEnableCloud?.();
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

  const serverDisplayName = getWorkspaceServerDisplayName({
    serverName: serverConfig?.serverName,
    baseUrl: server?.baseUrl,
    fallback: i18n["com.myoxus.settings.workspace.state.self-hosted"](),
  });

  const tags: string[] =
    ws.flavour === "local"
      ? [i18n["com.myoxus.settings.workspace.state.local"]()]
      : [
          serverDisplayName,
          ...(isShared
            ? [i18n["com.myoxus.workspace.type.shared"]()]
            : isOwner === false
              ? [i18n["com.myoxus.settings.workspace.state.joined"]()]
              : []),
        ];

  return (
    <Group gap="xs" wrap="wrap">
      {tags.map((item) => (
        <Badge key={item}>{item}</Badge>
      ))}
    </Group>
  );
}

/** Workspace avatar and display-name editor backed by Mantine `useForm`. */
export function ProfilePanel() {
  const i18n = useI18n();
  const ws = useService(WorkspaceService).workspace;
  const wsList = useService(WorkspacesService);
  const perm = useService(WorkspacePermissionService).permission;

  const currentName = useLiveData(ws.name$) ?? "";
  const avatarId = useLiveData(ws.avatar$);
  const isOwnerOrAdmin = useLiveData(perm.isOwnerOrAdmin$);
  const [avatarUrl, setAvatarUrl] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const form = useForm({ initialValues: { title: currentName } });
  useEffect(() => {
    form.setFieldValue("title", currentName);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentName]);

  useEffect(() => {
    let alive = true;
    let url: string | null = null;
    if (!avatarId) {
      setAvatarUrl(null);
      return;
    }
    void ws.engine.blob
      .get(avatarId)
      .then((rec) => {
        if (!alive || !rec) return;
        url = URL.createObjectURL(
          new Blob([new Uint8Array(rec.data)], { type: rec.mime }),
        );
        setAvatarUrl(url);
      })
      .catch(() => {});
    return () => {
      alive = false;
      if (url) URL.revokeObjectURL(url);
    };
  }, [avatarId, ws]);

  const candidate = form.values.title.trim();
  const dirty = Boolean(candidate && candidate !== currentName);

  const persistName = useAsyncCallback(async () => {
    if (!dirty || saving) return;
    setSaving(true);
    try {
      await wsList.updateWorkspaceName(ws, candidate);
      notify.success({ title: i18n["Update workspace name success"]() });
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setSaving(false);
    }
  }, [candidate, dirty, i18n, saving, ws, wsList]);

  const uploadAvatar = useAsyncCallback(
    async (file: File) => {
      try {
        const reduced = await validateAndReduceImage(file);
        const blobKey = `avatar-${Date.now()}`;
        await ws.engine.blob.set({
          key: blobKey,
          data: new Uint8Array(await reduced.arrayBuffer()),
          mime: reduced.type,
        });
        ws.setAvatar(blobKey);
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

  const canEdit = ws.flavour === "local" || Boolean(isOwnerOrAdmin);

  return (
    <SettingsRow name={i18n["Workspace Name"]()}>
      <Group gap="sm" align="center" wrap="nowrap">
        <Upload
          accept="image/gif,image/jpeg,image/jpg,image/png,image/svg"
          disabled={!canEdit}
          fileChange={uploadAvatar}
          data-testid="upload-avatar"
        >
          <Avatar
            size="lg"
            url={avatarUrl}
            name={currentName}
            hoverIcon={canEdit ? <CameraIcon /> : undefined}
            data-testid="workspace-setting-avatar"
            colorfulFallback
          />
        </Upload>
        {canEdit && avatarId ? (
          <Menu
            items={
              <MenuItem
                type="danger"
                prefixIcon={<RemoveIcon />}
                onSelect={() => ws.setAvatar("")}
              >
                {i18n["Remove photo"]()}
              </MenuItem>
            }
          >
            <Button variant="plain" size="compact">
              {i18n["Click to replace photo"]()}
            </Button>
          </Menu>
        ) : null}
        <Input
          data-testid="workspace-name-input"
          value={form.values.title}
          disabled={!canEdit}
          maxLength={64}
          onChange={(next) => form.setFieldValue("title", next)}
          onEnter={persistName}
        />
        {canEdit && dirty ? (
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

/** Public-access toggle backed by `WorkspaceShareSettingService`. */
export function Sharing() {
  const i18n = useI18n();
  const share = useService(WorkspaceShareSettingService).sharePreview;
  const isPublic = Boolean(useLiveData(share.public$));
  const deliveryEnabled = useLiveData(share.publicDeliveryEnabled$);
  const selectedCount = useLiveData(share.publicDocumentSelectionCount$) ?? 0;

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
                  : undefined,
              checked: isPublic,
              disabled: deliveryEnabled === false,
              onChange: () => setDialogOpen(true),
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
  const isOwner = useLiveData(
    useService(WorkspacePermissionService).permission.isOwner$,
  );
  if (ws.flavour === "local" || !isOwner) return null;
  return <Sharing />;
}

/** Default page-template settings panel; never materializes built-ins on mount. */
export function TemplatePanel() {
  const i18n = useI18n();
  const setting = useService(TemplateDocService).setting;
  const metaSvc = useService(DocDisplayMetaService);

  const enabled = Boolean(useLiveData(setting.enablePageTemplate$));
  const selectedId = useLiveData(setting.pageTemplateDocId$);
  const selectedTitle = useLiveData(
    selectedId ? metaSvc.title$(selectedId) : undefined,
  );

  return (
    <SchemaSettingsSection
      section={{
        id: "workspace-template",
        title: i18n["com.myoxus.settings.workspace.template.title"](),
        fields: [
          {
            kind: "switch",
            id: "enable-page-template",
            label: i18n["com.myoxus.settings.workspace.template.page"](),
            description:
              i18n["com.myoxus.settings.workspace.template.page-desc"](),
            checked: enabled,
            onChange: (next) => setting.togglePageTemplate(next),
          },
          ...(enabled
            ? [
                {
                  kind: "action" as const,
                  id: "page-template-picker",
                  label:
                    i18n[
                      "com.myoxus.settings.workspace.template.page-select"
                    ](),
                  control: (
                    <TemplateListMenu
                      onSelect={(docId: string) => {
                        void setting.updatePageTemplateDocId(docId);
                      }}
                    >
                      <MenuTrigger>
                        {selectedTitle ||
                          i18n[
                            "com.myoxus.settings.workspace.template.page-select"
                          ]()}
                      </MenuTrigger>
                    </TemplateListMenu>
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
  const { jumpToIndex } = useNavigateHelper();

  const entries = useLiveData(wsList.list.workspaces$);
  const activeWsId = useLiveData(ctx.workspaceId.$);
  const isOwner = useLiveData(permSvc.permission.isOwner$);
  const wsName = useLiveData(ws.name$) ?? "";

  const [open, setOpen] = useState(false);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    permSvc.permission.revalidate();
  }, [permSvc]);

  const ownerDelete = ws.flavour === "local" || Boolean(isOwner);
  const canProceed =
    !ownerDelete || typed.trim() === wsName.trim() || !wsName.trim();

  const execute = useAsyncCallback(async () => {
    if (!canProceed || busy) return;
    setBusy(true);
    try {
      if (ownerDelete) await wsList.deleteWorkspace(ws.meta);
      else await permSvc.leaveWorkspace();
      notify.success({ title: i18n["Successfully deleted"]() });
      setOpen(false);
      onCloseSetting();
      if (activeWsId === ws.id && !entries.some((w) => w.id !== ws.id)) {
        jumpToIndex();
      }
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setBusy(false);
    }
  }, [
    activeWsId,
    busy,
    canProceed,
    entries,
    i18n,
    jumpToIndex,
    onCloseSetting,
    ownerDelete,
    permSvc,
    ws,
    wsList,
  ]);

  const title = ownerDelete
    ? i18n["com.myoxus.workspaceDelete.title"]()
    : i18n["com.myoxus.deleteLeaveWorkspace.leave"]();
  const desc = ownerDelete
    ? i18n["com.myoxus.deleteLeaveWorkspace.description"]()
    : i18n["com.myoxus.deleteLeaveWorkspace.leaveDescription"]();

  return (
    <>
      <SettingsRow name={title} desc={desc}>
        <Button
          variant="error"
          data-testid="delete-workspace-button"
          onClick={() => {
            setTyped("");
            setOpen(true);
          }}
        >
          {ownerDelete ? title : i18n["Leave"]()}
        </Button>
      </SettingsRow>
      <ConfirmModal
        open={open}
        title={title}
        description={desc}
        confirmText={ownerDelete ? title : i18n["Leave"]()}
        cancelText={i18n["com.myoxus.confirmModal.button.cancel"]()}
        confirmButtonOptions={{
          variant: "error",
          loading: busy,
          disabled: !canProceed || busy,
        }}
        onConfirm={execute}
        onCancel={() => setOpen(false)}
      >
        {ownerDelete && wsName ? (
          <Input value={typed} placeholder={wsName} onChange={setTyped} />
        ) : null}
      </ConfirmModal>
    </>
  );
}

/** Cleanroom Workspace Preferences page uniting profile, labels, theme, sharing, templates, and danger zone. */
export function WorkspaceSettingDetail({
  onCloseSetting,
}: {
  onCloseSetting: () => void;
}) {
  const i18n = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const server = workspace.scope.get(WorkspaceServerService).server;
  const name = useLiveData(workspace.name$) ?? "";

  const resetLocalSync = useAsyncCallback(async () => {
    try {
      await workspace.engine.doc.resetSync();
      notify.success({ title: i18n["com.myoxus.resetSyncStatus.button"]() });
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    }
  }, [i18n, workspace]);

  return (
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
                    render: () => <EnableCloudPanel />,
                  },
                ]
              : []),
          ],
        }}
      />

      {server ? <PersonalWorkspaceThemeSettings /> : null}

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
  );
}
