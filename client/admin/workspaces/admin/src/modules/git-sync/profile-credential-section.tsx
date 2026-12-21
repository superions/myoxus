// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { GitSyncAuthMethod } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  FormSelect,
  Input,
  PasswordInput,
  SettingsSwitchRow,
  Textarea,
} from "@myoxus/ui-facade";

import type { SelectOption } from "./profile-schedule-section";

export interface ProfileCredentialSectionProps {
  isEditing: boolean;
  enabled: boolean;
  onEnabledChange: (value: boolean) => void;
  authMethod: GitSyncAuthMethod;
  authOptions: readonly SelectOption<GitSyncAuthMethod>[];
  onAuthMethodChange: (value: GitSyncAuthMethod) => void;
  token: string;
  onTokenChange: (value: string) => void;
  tokenError?: string;
  username: string;
  onUsernameChange: (value: string) => void;
  usernameError?: string;
  password: string;
  onPasswordChange: (value: string) => void;
  passwordError?: string;
  sshPrivateKey: string;
  onSshPrivateKeyChange: (value: string) => void;
  sshPrivateKeyError?: string;
}

/**
 * Credential inputs with inline validation errors (for profile creation) or
 * profile enablement switch (for profile editing) extracted from `ProfileForm`.
 */
export function ProfileCredentialSection({
  isEditing,
  enabled,
  onEnabledChange,
  authMethod,
  authOptions,
  onAuthMethodChange,
  token,
  onTokenChange,
  tokenError,
  username,
  onUsernameChange,
  usernameError,
  password,
  onPasswordChange,
  passwordError,
  sshPrivateKey,
  onSshPrivateKeyChange,
  sshPrivateKeyError,
}: ProfileCredentialSectionProps) {
  const i18n = useI18n();

  if (isEditing) {
    return (
      <SettingsSwitchRow
        label={i18n.t("admin.git-sync.profiles.status.enabled")}
        checked={enabled}
        onChange={onEnabledChange}
      />
    );
  }

  return (
    <>
      <FormSelect
        label={i18n.t("com.myoxus.integration.git-sync.field.auth-method")}
        value={authMethod}
        data={[...authOptions]}
        onChange={(value) => onAuthMethodChange(value as GitSyncAuthMethod)}
      />
      {authMethod === GitSyncAuthMethod.HttpsToken ? (
        <PasswordInput
          label={i18n.t("com.myoxus.integration.git-sync.field.token")}
          value={token}
          onChange={onTokenChange}
          error={tokenError}
        />
      ) : null}
      {authMethod === GitSyncAuthMethod.HttpsPassword ? (
        <>
          <Input
            label={i18n.t("com.myoxus.integration.git-sync.field.username")}
            block
            value={username}
            onChange={onUsernameChange}
            error={usernameError}
          />
          <PasswordInput
            label={i18n.t("com.myoxus.integration.git-sync.field.password")}
            value={password}
            onChange={onPasswordChange}
            error={passwordError}
          />
        </>
      ) : null}
      {authMethod === GitSyncAuthMethod.SshKey ? (
        <Textarea
          label={i18n.t(
            "com.myoxus.integration.git-sync.field.ssh-private-key",
          )}
          value={sshPrivateKey}
          onChange={onSshPrivateKeyChange}
          error={sshPrivateKeyError}
          mono
        />
      ) : null}
    </>
  );
}
