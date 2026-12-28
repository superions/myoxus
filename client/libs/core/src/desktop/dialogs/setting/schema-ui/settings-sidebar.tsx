// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useCatchEventCallback } from "@myoxus/core/components/hooks/use-catch-event-hook";
import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import type {
  SettingTab,
  UserSettingTab,
  WorkspaceSettingTab,
} from "@myoxus/core/modules/dialogs/constant";
import { AuthService } from "@myoxus/core/modules/server";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import {
  Avatar,
  BrandAssetImage,
  Button,
  Group,
  MyoxusText,
  NavLink,
  SettingsSidebarContent,
  SettingsSidebarRoot,
  SettingsSidebarTitle,
  Stack,
} from "@myoxus/ui-facade";
import type { ReactNode } from "react";

import { useGeneralSettingList } from "../general-setting";
import type { SettingSidebarItem } from "../types";
import { useWorkspaceSettingList } from "../workspace-setting";

export type UserInfoProps = {
  readonly active: boolean;
  readonly onAccountSettingClick: () => void;
};

/** Compact identity navigation card for an authenticated account. */
export function UserInfo({ onAccountSettingClick, active }: UserInfoProps) {
  const identity = useLiveData(useService(AuthService).session.account$);
  if (!identity) return null;

  return (
    <NavLink
      active={active}
      data-testid="user-info-card"
      label={identity.label}
      description={identity.email}
      leftSection={
        <Avatar
          size="sm"
          url={identity.avatar}
          name={identity.label}
          colorfulFallback
        />
      }
      onClick={onAccountSettingClick}
    />
  );
}

/** Sign-in CTA displaying runtime product branding with static mark fallback. */
export function SignInButton() {
  const i18n = useI18n();
  const dialogHub = useService(GlobalDialogService);

  const launchSignIn = useCatchEventCallback(() => {
    track.$.settingsPanel.menu.openSettings();
    dialogHub.open("sign-in", {});
  }, [dialogHub]);

  return (
    <Button
      variant="plain"
      block
      data-testid="settings-signin-button"
      onClick={launchSignIn}
    >
      <Group gap="sm" align="center" wrap="nowrap">
        <BrandAssetImage
          slot="productMark"
          alt="Myoxus Product Mark"
          style={{ width: "1.75rem", height: "1.75rem" }}
        />
        <Stack gap="2xs" align="flex-start">
          <MyoxusText typographySlot="body-small" tone="primary">
            {i18n["com.myoxus.settings.sign"]()}
          </MyoxusText>
          <MyoxusText typographySlot="caption" tone="secondary">
            {i18n["com.myoxus.setting.sign.message"]()}
          </MyoxusText>
        </Stack>
      </Group>
    </Button>
  );
}

function SettingsNavRail<T extends SettingTab>({
  heading,
  testId,
  headerSlot,
  entries,
  selected,
  onSelect,
}: {
  heading: string;
  testId: string;
  headerSlot?: ReactNode;
  entries: readonly SettingSidebarItem<T>[];
  selected: T;
  onSelect: (tab: T) => void;
}) {
  return (
    <SettingsSidebarRoot data-testid={testId}>
      <SettingsSidebarTitle>{heading}</SettingsSidebarTitle>
      {headerSlot}
      <SettingsSidebarContent>
        <Stack gap="2xs">
          {entries.map((entry) => (
            <NavLink
              key={entry.key}
              active={selected === entry.key}
              data-testid={entry.testId}
              label={entry.title}
              leftSection={entry.icon}
              onClick={() => onSelect(entry.key)}
            />
          ))}
        </Stack>
      </SettingsSidebarContent>
    </SettingsSidebarRoot>
  );
}

/** User/personal settings navigation sidebar. */
export function UserSettingsSidebar({
  activeTab,
  onTabChange,
}: {
  activeTab: UserSettingTab;
  onTabChange: (tab: UserSettingTab) => void;
}) {
  const i18n = useI18n();
  const authState = useLiveData(useService(AuthService).session.status$);
  const generalEntries = useGeneralSettingList();

  return (
    <SettingsNavRail
      heading={i18n["com.myoxus.settingSidebar.title"]()}
      testId="user-settings-sidebar"
      headerSlot={
        authState === "authenticated" ? (
          <UserInfo
            active={activeTab === "account"}
            onAccountSettingClick={() => onTabChange("account")}
          />
        ) : authState === "unauthenticated" ? (
          <SignInButton />
        ) : null
      }
      entries={generalEntries}
      selected={activeTab}
      onSelect={onTabChange}
    />
  );
}

/** Workspace-scoped settings navigation sidebar. */
export function WorkspaceSettingsSidebar({
  activeTab,
  onTabChange,
}: {
  activeTab: WorkspaceSettingTab;
  onTabChange: (tab: WorkspaceSettingTab) => void;
}) {
  const i18n = useI18n();
  const workspaceEntries = useWorkspaceSettingList();

  return (
    <SettingsNavRail
      heading={i18n["com.myoxus.settingSidebar.settings.workspace"]()}
      testId="workspace-settings-sidebar"
      entries={workspaceEntries}
      selected={activeTab}
      onSelect={onTabChange}
    />
  );
}
