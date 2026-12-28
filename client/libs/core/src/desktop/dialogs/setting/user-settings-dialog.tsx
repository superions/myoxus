// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DialogComponentProps } from "@myoxus/core/modules/dialogs";
import type {
  UserSettingTab,
  WORKSPACE_DIALOG_SCHEMA,
} from "@myoxus/core/modules/dialogs/constant";
import { AuthService } from "@myoxus/core/modules/server";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import { useEffect } from "react";

import { AccountSetting } from "./account-setting";
import {
  SettingsDialogFrame,
  type SettingsDialogRenderProps,
} from "./dialog-frame";
import { GeneralSetting } from "./general-setting";
import { AccountSecuritySection } from "./schema-ui/account-security-section";
import { UserSettingsSidebar } from "./setting-sidebar";

const AUTHENTICATED_USER_SETTING_TABS = new Set<UserSettingTab>([
  "account",
  "security",
  "notifications",
]);

export function resolveVisibleUserSettingTab(
  activeTab: UserSettingTab,
  loginStatus: string | null | undefined,
): UserSettingTab | null {
  if (!AUTHENTICATED_USER_SETTING_TABS.has(activeTab)) {
    return activeTab;
  }
  if (loginStatus === "authenticated") {
    return activeTab;
  }
  if (loginStatus === "unauthenticated") {
    return "appearance";
  }
  return null;
}

const UserSettingsContent = ({
  activeTab,
  onTabChange,
}: SettingsDialogRenderProps<UserSettingTab>) => {
  const loginStatus = useLiveData(useService(AuthService).session.status$);
  const resolvedTab = resolveVisibleUserSettingTab(activeTab, loginStatus);

  useEffect(() => {
    if (
      loginStatus === "unauthenticated" &&
      AUTHENTICATED_USER_SETTING_TABS.has(activeTab)
    ) {
      onTabChange("appearance");
    }
  }, [activeTab, loginStatus, onTabChange]);

  if (resolvedTab === null) {
    return null;
  }
  if (resolvedTab === "account") {
    return <AccountSetting />;
  }
  if (resolvedTab === "security") {
    return <AccountSecuritySection />;
  }
  return <GeneralSetting activeTab={resolvedTab} />;
};

export const UserSettingDialog = ({
  close,
  activeTab = "appearance",
  scrollAnchor,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["user-settings"]>) => {
  const t = useI18n();
  const ariaLabel = t["com.myoxus.settingSidebar.title"]();

  return (
    <SettingsDialogFrame
      ariaLabel={ariaLabel}
      close={close}
      initialActiveTab={activeTab}
      renderContent={(props) => <UserSettingsContent {...props} />}
      renderSidebar={({ activeTab, onTabChange }) => (
        <UserSettingsSidebar activeTab={activeTab} onTabChange={onTabChange} />
      )}
      scrollAnchor={scrollAnchor}
    />
  );
};
