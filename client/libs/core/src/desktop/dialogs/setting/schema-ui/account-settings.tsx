// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { Upload } from "@myoxus/core/components/pure/file-upload";
import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import { AuthService, DefaultServerService } from "@myoxus/core/modules/server";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import { CameraIcon, RemoveIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Avatar,
  Button,
  ConfirmModal,
  Group,
  Input,
  Menu,
  MenuItem,
  notify,
  SettingsPage,
  SettingsRow,
  SettingsSection,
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

  const picker = (
    <Upload
      accept="image/gif,image/jpeg,image/jpg,image/png,image/svg"
      fileChange={onFilePicked}
      data-testid="upload-user-avatar"
    >
      <Avatar
        size="lg"
        url={profile.avatar}
        name={profile.label}
        hoverIcon={<CameraIcon />}
        data-testid="user-setting-avatar"
        colorfulFallback
      />
    </Upload>
  );

  if (!profile.avatar) return picker;

  return (
    <Group gap="xs" align="center">
      {picker}
      <Menu
        items={
          <MenuItem
            type="danger"
            prefixIcon={<RemoveIcon />}
            onSelect={onClearAvatar}
          >
            {i18n["Remove photo"]()}
          </MenuItem>
        }
      >
        <Button variant="plain" size="compact">
          {i18n["Click to replace photo"]()}
        </Button>
      </Menu>
    </Group>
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

/** Destructive account removal row with typed identity confirmation. */
export function DeleteAccount() {
  const i18n = useI18n();
  const authSvc = useService(AuthService);
  const defaultServer = useService(DefaultServerService).server;
  const serverCfg = useLiveData(defaultServer.config$);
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
      await authSvc.deleteAccount();
      setModalOpen(false);
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setRemoving(false);
    }
  }, [authSvc, confirmed, removing]);

  if (!profile) return null;

  const serverLabel = serverCfg?.serverName || defaultServer.baseUrl;

  return (
    <>
      <SettingsRow
        name={i18n["com.myoxus.setting.account.delete-from-server"]({
          server: serverLabel,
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
        description={i18n["com.myoxus.setting.account.delete.message"]()}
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
        <Input
          value={typedValue}
          placeholder={i18n[
            "com.myoxus.setting.account.delete.input-placeholder"
          ]()}
          onChange={setTypedValue}
        />
      </ConfirmModal>
    </>
  );
}

/** Declarative cleanroom Account Settings page over `SchemaSettingsSection`. */
export function AccountSetting() {
  const i18n = useI18n();
  const authSvc = useService(AuthService);
  const dialogHub = useService(GlobalDialogService);
  const profile = useLiveData(authSvc.session.account$);

  const performSignOut = useAsyncCallback(async () => {
    try {
      await authSvc.signOut();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    }
  }, [authSvc]);

  if (!profile) return null;

  const hasPassword = Boolean(profile.info?.hasPassword);
  const emailVerified = Boolean(profile.info?.emailVerified);

  const sections: readonly SettingSectionSpec[] = [
    {
      id: "account-profile",
      title: i18n["com.myoxus.settings.profile.name"](),
      fields: [
        { kind: "custom", id: "avatar-name", render: () => <AvatarAndName /> },
        {
          kind: "action",
          id: "email",
          label: i18n["com.myoxus.settings.email"](),
          description: profile.email,
          control: (
            <Button
              onClick={() =>
                dialogHub.open("verify-email", { changeEmail: emailVerified })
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
            <Button onClick={() => dialogHub.open("change-password", {})}>
              {hasPassword
                ? i18n["com.myoxus.settings.password.action.change"]()
                : i18n["com.myoxus.settings.password.action.set"]()}
            </Button>
          ),
        },
      ],
    },
    {
      id: "account-session",
      title: i18n["Sign out"](),
      fields: [
        {
          kind: "action",
          id: "sign-out",
          label: i18n["Sign out"](),
          description: i18n["com.myoxus.setting.sign.out.message"](),
          control: (
            <Button data-testid="sign-out-button" onClick={performSignOut}>
              {i18n["Sign out"]()}
            </Button>
          ),
        },
        { kind: "custom", id: "delete", render: () => <DeleteAccount /> },
      ],
    },
  ];

  return (
    <SettingsPage
      title={i18n["com.myoxus.setting.account"]()}
      subtitle={i18n["com.myoxus.setting.account.message"]()}
      testId="account-title"
    >
      <SchemaSettingsSection section={sections[0]} />
      <SettingsSection title={i18n["Storage"]()}>
        <AccountStorageMeter />
      </SettingsSection>
      <SchemaSettingsSection section={sections[1]} />
    </SettingsPage>
  );
}
