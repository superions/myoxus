// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useSignOut } from "@myoxus/core/components/hooks/myoxus/use-sign-out";
import { Upload } from "@myoxus/core/components/pure/file-upload";
import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import {
  AuthService,
  ServerService,
  UserPreferencesService,
} from "@myoxus/core/modules/server";
import { AssistancePreference } from "@myoxus/core/modules/server/views/assistance-preference";
import { UserFriendlyError } from "@myoxus/error";
import { Trans, useI18n } from "@myoxus/i18n";
import { ArrowRightSmallIcon, CameraIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import {
  Avatar,
  Button,
  ConfirmModal,
  Group,
  Input,
  MyoxusText,
  notify,
  SettingsDangerZone,
  SettingsPage,
  SettingsRow,
  SettingsSection,
  Stack,
  useForm,
} from "@myoxus/ui-facade";
import { useEffect, useState } from "react";

import {
  SchemaSettingsSection,
  type SettingSectionSpec,
} from "./schema-renderer";
import { AccountStorageMeter } from "./storage-meter";

/** Account storage progress wrapper backed by cleanroom `AccountStorageMeter`. */
export const StorageProgress = () => <AccountStorageMeter />;

/** Avatar uploader and removal trigger for the signed-in account. */
export function UserAvatar() {
  const i18n = useI18n();
  const authSession = useService(AuthService).session;
  const profile = useLiveData(authSession.account$);

  const onFilePicked = useAsyncCallback(
    async (file: File) => {
      try {
        await authSession.uploadAvatar(file);
        notify.success({
          title: i18n["com.myoxus.settings.account.avatar.upload-success"](),
        });
      } catch (err) {
        notify.error({
          title: i18n["com.myoxus.settings.account.avatar.upload-failed"](),
          message: UserFriendlyError.fromAny(err).message,
        });
      }
    },
    [authSession, i18n],
  );

  const onClearAvatar = useAsyncCallback(async () => {
    try {
      await authSession.removeAvatar();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    }
  }, [authSession]);

  if (!profile) return null;

  return (
    <Upload
      accept="image/gif,image/jpeg,image/jpg,image/png,image/svg"
      fileChange={onFilePicked}
      data-testid="upload-user-avatar"
    >
      <Avatar
        size="xl"
        url={profile.avatar}
        name={profile.label}
        hoverIcon={<CameraIcon />}
        onRemove={profile.avatar ? onClearAvatar : undefined}
        avatarTooltipOptions={{ content: i18n["Click to replace photo"]() }}
        removeTooltipOptions={{ content: i18n["Remove photo"]() }}
        data-testid="user-setting-avatar"
        removeButtonProps={{
          "data-testid": "user-setting-remove-avatar-button",
        }}
        colorfulFallback
      />
    </Upload>
  );
}

/** Profile display-name & avatar control backed by Mantine `useForm`. */
export function AvatarAndName() {
  const i18n = useI18n();
  const authSession = useService(AuthService).session;
  const profile = useLiveData(authSession.account$);
  const [persisting, setPersisting] = useState(false);

  const form = useForm({
    initialValues: { displayName: profile?.label ?? "" },
  });
  useEffect(() => {
    form.setFieldValue("displayName", profile?.label ?? "");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [profile?.label]);

  const candidate = form.values.displayName.trim();
  const hasChanges = Boolean(
    profile && candidate && candidate !== profile.label,
  );

  const commitName = useAsyncCallback(async () => {
    if (!hasChanges || persisting) return;
    setPersisting(true);
    try {
      await authSession.updateLabel(candidate);
    } catch (err) {
      notify.error({
        title: i18n["com.myoxus.settings.account.name.update-failed"](),
        message: UserFriendlyError.fromAny(err).message,
      });
    } finally {
      setPersisting(false);
    }
  }, [authSession, candidate, hasChanges, i18n, persisting]);

  if (!profile) return null;

  return (
    <SettingsRow
      name={i18n["com.myoxus.settings.profile.name"]()}
      desc={i18n["com.myoxus.settings.profile.message"]()}
    >
      <Group gap="sm" align="center" wrap="nowrap">
        <UserAvatar />
        <Input
          data-testid="user-name-input"
          aria-label={i18n["com.myoxus.settings.profile.name"]()}
          value={form.values.displayName}
          placeholder={i18n["com.myoxus.settings.profile.placeholder"]()}
          maxLength={64}
          onChange={(next) => form.setFieldValue("displayName", next)}
          onEnter={commitName}
        />
        {hasChanges ? (
          <Button
            variant="primary"
            loading={persisting}
            data-testid="save-user-name"
            onClick={commitName}
          >
            {i18n["com.myoxus.editCollection.save"]()}
          </Button>
        ) : null}
      </Group>
    </SettingsRow>
  );
}

/** Destructive account removal row scoped to the active `ServerService`. */
export function DeleteAccount() {
  const i18n = useI18n();
  const authSvc = useService(AuthService);
  const server = useService(ServerService).server;
  const serverCfg = useLiveData(server.config$);
  const profile = useLiveData(authSvc.session.account$);

  const [modalOpen, setModalOpen] = useState(false);
  const [typedValue, setTypedValue] = useState("");
  const [removing, setRemoving] = useState(false);

  const expected = profile?.email ?? profile?.label ?? "";
  const confirmed = Boolean(expected && typedValue.trim() === expected);

  const executeRemoval = useAsyncCallback(async () => {
    if (!confirmed || removing) return;
    setRemoving(true);
    try {
      track.$.$.auth.deleteAccount();
      await authSvc.deleteAccount();
      setModalOpen(false);
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setRemoving(false);
    }
  }, [authSvc, confirmed, removing]);

  if (!profile) return null;

  const serverName = serverCfg?.serverName || server.baseUrl;
  const serverDisplay =
    server.id !== "myoxus-cloud" && serverCfg?.serverName
      ? `${serverCfg.serverName} (${server.baseUrl})`
      : serverName;

  return (
    <SettingsDangerZone>
      <SettingsRow
        name={i18n["com.myoxus.setting.account.delete-from-server"]({
          server: serverName,
        })}
        desc={i18n["com.myoxus.setting.account.delete.message"]()}
      >
        <Button
          variant="error"
          data-testid="delete-account-button"
          onClick={() => {
            setTypedValue("");
            setModalOpen(true);
          }}
        >
          {i18n["com.myoxus.setting.account.delete.confirm-button"]()}
        </Button>
      </SettingsRow>
      <ConfirmModal
        open={modalOpen}
        title={i18n["com.myoxus.setting.account.delete.confirm-title"]()}
        confirmText={i18n["com.myoxus.setting.account.delete.confirm-button"]()}
        cancelText={i18n["com.myoxus.confirmModal.button.cancel"]()}
        confirmButtonOptions={{
          variant: "error",
          loading: removing,
          disabled: !confirmed || removing,
        }}
        onConfirm={executeRemoval}
        onCancel={() => setModalOpen(false)}
      >
        <Stack gap="sm">
          <MyoxusText tone="secondary">
            <Trans
              i18nKey="com.myoxus.setting.account.delete.confirm-delete-description-1"
              values={{ server: serverDisplay }}
              components={{ 1: <strong /> }}
            />
          </MyoxusText>
          <MyoxusText tone="secondary">
            <Trans
              i18nKey="com.myoxus.setting.account.delete.confirm-delete-description-2"
              values={{ email: expected }}
              components={{ 1: <strong /> }}
            />
          </MyoxusText>
          <Input
            value={typedValue}
            placeholder={i18n[
              "com.myoxus.setting.account.delete.input-placeholder"
            ]()}
            onChange={setTypedValue}
          />
        </Stack>
      </ConfirmModal>
    </SettingsDangerZone>
  );
}

/** Declarative cleanroom Account Settings page over `SchemaSettingsSection`. */
export function AccountSetting() {
  const i18n = useI18n();
  const authSvc = useService(AuthService);
  const serverService = useService(ServerService);
  const preferences = useService(UserPreferencesService);
  const dialogHub = useService(GlobalDialogService);
  const openSignOutModal = useSignOut();
  const profile = useLiveData(authSvc.session.account$);

  useEffect(() => {
    authSvc.session.revalidate();
  }, [authSvc.session]);

  if (!profile) return null;

  const hasPassword = Boolean(profile.info?.hasPassword);
  const emailVerified = Boolean(profile.info?.emailVerified);
  const serverUrl = serverService.server.baseUrl;

  const profileSection: SettingSectionSpec = {
    id: "account-profile",
    title: i18n["com.myoxus.settings.account.section.profile"](),
    fields: [
      { kind: "custom", id: "avatar-name", render: () => <AvatarAndName /> },
    ],
  };

  const credentialsSection: SettingSectionSpec = {
    id: "account-credentials",
    title: i18n["com.myoxus.settings.account.section.credentials"](),
    fields: [
      {
        kind: "action",
        id: "email",
        label: i18n["com.myoxus.settings.email"](),
        description: profile.email,
        control: (
          <Button
            onClick={() =>
              dialogHub.open("verify-email", {
                server: serverUrl,
                changeEmail: emailVerified,
              })
            }
          >
            {emailVerified
              ? i18n["com.myoxus.settings.email.action.change"]()
              : i18n["com.myoxus.settings.email.action.verify"]()}
          </Button>
        ),
      },
      {
        kind: "action",
        id: "password",
        label: i18n["com.myoxus.settings.password"](),
        description: i18n["com.myoxus.settings.password.message"](),
        control: (
          <Button
            onClick={() =>
              dialogHub.open("change-password", { server: serverUrl })
            }
          >
            {hasPassword
              ? i18n["com.myoxus.settings.password.action.change"]()
              : i18n["com.myoxus.settings.password.action.set"]()}
          </Button>
        ),
      },
      {
        kind: "custom",
        id: "sign-out",
        render: () => (
          <SettingsRow
            name={i18n["Sign out"]()}
            desc={i18n["com.myoxus.setting.sign.out.message"]()}
            data-testid="sign-out-button"
            onClick={openSignOutModal}
          >
            <ArrowRightSmallIcon />
          </SettingsRow>
        ),
      },
    ],
  };

  return (
    <SettingsPage
      title={i18n["com.myoxus.setting.account"]()}
      subtitle={i18n["com.myoxus.setting.account.message"]()}
      testId="account-title"
    >
      <SchemaSettingsSection section={profileSection} />

      <SettingsSection title={i18n["com.myoxus.assistance.title"]()}>
        <AssistancePreference service={preferences} useModeLabel />
      </SettingsSection>

      <SchemaSettingsSection section={credentialsSection} />

      <SettingsSection title={i18n["Storage"]()}>
        <AccountStorageMeter />
      </SettingsSection>

      <DeleteAccount />
    </SettingsPage>
  );
}
