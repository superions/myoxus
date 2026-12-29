// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { MenuItem } from "@myoxus/core/modules/app-sidebar/views";
import {
  GlobalDialogService,
  WorkspaceDialogService,
} from "@myoxus/core/modules/dialogs";
import { NotificationCountService } from "@myoxus/core/modules/notification";
import { useDownloadUrl } from "@myoxus/core/modules/open-in-app/get-download-url";
import {
  type AuthAccountInfo,
  AuthService,
  ServerService,
  UserFeatureService,
} from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import {
  AccountIcon,
  AdminIcon,
  DownloadIcon,
  MoreVerticalIcon,
  NotificationIcon,
  SignOutIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import {
  Fragment,
  type ReactNode,
  useCallback,
  useEffect,
  useState,
} from "react";

import { useSignOut } from "../hooks/myoxus/use-sign-out";
import { NotificationList } from "../notification";

type AccountMenuEntry = {
  icon: ReactNode;
  id: string;
  label: string;
  onTrigger: () => void;
  testId?: string;
};

const POPOVER_WIDTH_OPTIONS: UI.MenuProps["contentOptions"] = {
  panelWidth: "wide",
};

/** Unread notification bell button opening the live notification feed popover or inbox route. */
export function NotificationButton(props: { compact?: boolean }) {
  const isCompact = Boolean(props.compact);
  const copy = useI18n();
  const counter = useService(NotificationCountService);
  const workbenchApi = useService(WorkbenchService).workbench;
  const unreadTotal = useLiveData(counter.count$);
  const [popoverOpen, setPopoverOpen] = useState(false);

  const heading = copy["com.myoxus.rootAppSidebar.notifications"]();

  const togglePopover = useCallback(
    (nextOpen: boolean) => {
      if (nextOpen) {
        track.$.sidebar.notifications.openInbox({
          unreadCount: counter.count$.value,
        });
      }
      setPopoverOpen(nextOpen);
    },
    [counter],
  );

  const goToInbox = useCallback(() => {
    setPopoverOpen(false);
    workbenchApi.open("/inbox?read=unread&type=all", { at: "active" });
  }, [workbenchApi]);

  const unreadPill =
    unreadTotal > 0 ? (
      <UI.Badge
        aria-label={`${heading}: ${unreadTotal}`}
        data-myoxus-ui-role="sidebar-notification-badge"
        surface="floating"
        tone="info"
      >
        {unreadTotal > 99 ? "99+" : String(unreadTotal)}
      </UI.Badge>
    ) : undefined;

  const anchor = isCompact ? (
    <UI.IconButton
      aria-label={heading}
      data-testid="notification-button"
      tooltip={heading}
      tooltipOptions={{ opened: popoverOpen ? false : undefined }}
      variant={popoverOpen ? "secondary" : "plain"}
    >
      <NotificationIcon />
    </UI.IconButton>
  ) : (
    <MenuItem
      active={popoverOpen}
      icon={<NotificationIcon />}
      postfix={unreadPill}
    >
      <span data-testid="notification-button">{heading}</span>
    </MenuItem>
  );

  const dropdown = (
    <UI.Menu
      contentOptions={{
        align: "start",
        panelPadding: "none",
        panelWidth: "wide",
        side: isCompact ? "bottom" : "right",
      }}
      items={<NotificationList showWorkspaceContext onOpenInbox={goToInbox} />}
      rootOptions={{ onOpenChange: togglePopover, open: popoverOpen }}
    >
      {anchor}
    </UI.Menu>
  );

  if (!isCompact) {
    return dropdown;
  }

  return (
    <UI.CountIndicator
      count={unreadTotal}
      data-myoxus-ui-role="sidebar-notification-indicator"
      style={
        !BUILD_CONFIG.isElectron
          ? unreadTotal >= 10
            ? { marginInlineEnd: "var(--mantine-spacing-md)" }
            : unreadTotal > 0
              ? { marginInlineEnd: "var(--mantine-spacing-sm)" }
              : undefined
          : undefined
      }
    >
      {dropdown}
    </UI.CountIndicator>
  );
}

function AccountMenuGroups({ profile }: { profile: AuthAccountInfo }) {
  const copy = useI18n();
  const dialogs = useService(WorkspaceDialogService);
  const serverBase = useService(ServerService).server.baseUrl;
  const userFeature = useService(UserFeatureService).userFeature;
  const isAdmin = useLiveData(userFeature.isAdmin$);
  const downloadUrl = useDownloadUrl();
  const triggerSignOut = useSignOut();

  useEffect(() => {
    userFeature.revalidate();
  }, [userFeature]);

  const sections: readonly (readonly AccountMenuEntry[])[] = [
    [
      {
        icon: <AccountIcon />,
        id: "account-settings",
        label: copy["com.myoxus.workspace.cloud.account.settings"](),
        onTrigger: () => {
          track.$.navigationPanel.profileAndBadge.openSettings({
            to: "account",
          });
          dialogs.open("user-settings", { activeTab: "account" });
        },
        testId: "workspace-modal-account-settings-option",
      },
      {
        icon: <DownloadIcon />,
        id: "download-desktop",
        label: copy["com.myoxus.other-page.nav.download-app"](),
        onTrigger: () => {
          window.open(downloadUrl, "_blank", "noopener,noreferrer");
        },
      },
    ],
    [
      ...(isAdmin
        ? [
            {
              icon: <AdminIcon />,
              id: "admin-console",
              label: copy["com.myoxus.workspace.cloud.account.admin"](),
              onTrigger: () => {
                window.open(
                  `${serverBase}/admin`,
                  "_blank",
                  "noopener,noreferrer",
                );
              },
              testId: "workspace-modal-account-admin-option",
            },
          ]
        : []),
      {
        icon: <SignOutIcon />,
        id: "sign-out",
        label: copy["com.myoxus.workspace.cloud.account.logout"](),
        onTrigger: triggerSignOut,
        testId: "workspace-modal-sign-out-option",
      },
    ],
  ];

  const identityCard = (
    <UI.MenuDetailRow
      data-myoxus-ui-role="sidebar-account-summary"
      data-testid="user-info-card"
      density="spacious"
      justify="start"
      panelWidth="wide"
    >
      <UI.SidebarIdentitySummary>
        <UI.Avatar colorfulFallback name={profile.label} url={profile.avatar} />
        <UI.SidebarIdentityText>
          <UI.MyoxusText
            component="span"
            data-myoxus-ui-role="sidebar-account-name"
            fallbackSlot="body-small"
            truncate
            typographySlot="nav"
          >
            {profile.label}
          </UI.MyoxusText>
          <UI.MyoxusText
            component="span"
            data-myoxus-ui-role="sidebar-account-email"
            fallbackSlot="body-small"
            tone="secondary"
            truncate
            typographySlot="caption"
          >
            {profile.email}
          </UI.MyoxusText>
        </UI.SidebarIdentityText>
      </UI.SidebarIdentitySummary>
    </UI.MenuDetailRow>
  );

  return (
    <>
      {identityCard}
      {sections.map((group, idx) => (
        <Fragment key={idx}>
          <UI.MenuSeparator />
          {group.map((entry) => (
            <UI.MenuItem
              key={entry.id}
              data-testid={entry.testId}
              onClick={entry.onTrigger}
              prefixIcon={entry.icon}
            >
              {entry.label}
            </UI.MenuItem>
          ))}
        </Fragment>
      ))}
    </>
  );
}

/** Sidebar footer profile row and account popover menu (or sign-in prompt when logged out). */
export function UserInfo() {
  const copy = useI18n();
  const profile = useLiveData(useService(AuthService).session.account$);
  const globalDialogs = useService(GlobalDialogService);

  if (!profile) {
    const signInText = copy["Sign in"]();
    return (
      <UI.SidebarNavItem
        data-myoxus-ui-role="sidebar-user-row"
        data-testid="sidebar-user-avatar"
        leading={
          <UI.Avatar name={signInText}>
            <AccountIcon aria-hidden />
          </UI.Avatar>
        }
        onClick={() => globalDialogs.open("sign-in", {})}
      >
        {signInText}
      </UI.SidebarNavItem>
    );
  }

  return (
    <UI.Menu
      contentOptions={POPOVER_WIDTH_OPTIONS}
      items={<AccountMenuGroups profile={profile} />}
    >
      <UI.SidebarNavItem
        actions={<MoreVerticalIcon />}
        data-myoxus-ui-role="sidebar-user-row"
        data-testid="sidebar-user-avatar"
        leading={
          <UI.Avatar
            colorfulFallback
            name={profile.label}
            url={profile.avatar}
          />
        }
      >
        <UI.SidebarIdentityText>
          <UI.MyoxusText
            component="span"
            data-myoxus-ui-role="sidebar-user-name"
            truncate
          >
            {profile.label}
          </UI.MyoxusText>
        </UI.SidebarIdentityText>
      </UI.SidebarNavItem>
    </UI.Menu>
  );
}
