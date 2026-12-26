/**
 * User avatar and dropdown in the sidebar footer.
 *
 * Shows the current user's avatar, display name, and an Admin badge.
 * The dropdown provides a Logout action that calls the sign-out endpoint
 * and revalidates the current-user query.
 * Supports collapsed (icon-only) and expanded layouts.
 */
import {
  getUserPreferencesQuery,
  type GetUserPreferencesQuery,
  updateUserPreferencesMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { MoonIcon, MoreVerticalIcon, SunIcon } from "@myoxus/icons/react";
import {
  Avatar,
  Badge,
  IconButton,
  Menu,
  MenuItem,
  MenuSeparator,
  MenuSub,
  notify,
  SidebarIdentitySummary,
  SidebarIdentityText,
  SidebarUserMain,
  SidebarUserName,
  SidebarUserRow,
} from "@myoxus/ui-facade";
import { useMyoxusTheme } from "@myoxus/ui-facade/provider";
import { useCallback, useEffect, useRef } from "react";
import { type Key, useSWRConfig } from "swr";

import { signOutAdminSession } from "../../api/auth-session-api";
import { useMutation } from "../../use-mutation";
import { ADMIN_GRAPHQL_CACHE_NAMESPACE } from "../../use-query";
import { buildAdminSignInUrl } from "../auth/redirect";
import {
  beginColorModeWrite,
  endColorModeWrite,
  getLatestServerColorMode,
  recordServerColorMode,
} from "../branding/accent-theme";
import { useCurrentUser, useRevalidateCurrentUser } from "../common";
import { isThemeMode, type ThemeMode } from "../theme/theme-contract";

const COLOR_MODE_OPTIONS: readonly {
  mode: ThemeMode;
  labelKey:
    | "admin.design.mode.system"
    | "admin.design.mode.light"
    | "admin.design.mode.dark";
}[] = [
  { mode: "system", labelKey: "admin.design.mode.system" },
  { mode: "light", labelKey: "admin.design.mode.light" },
  { mode: "dark", labelKey: "admin.design.mode.dark" },
];

function isUserPreferencesCacheKey(key: Key): boolean {
  return (
    Array.isArray(key) &&
    key[0] === ADMIN_GRAPHQL_CACHE_NAMESPACE &&
    key[1] === getUserPreferencesQuery.id
  );
}

interface UserDropdownProps {
  isCollapsed: boolean;
}

function AdminBadge() {
  const i18n = useI18n();
  return (
    <Badge tone="info">
      {i18n.t("admin.organization.members.badge.admin")}
    </Badge>
  );
}

const UserInfo = ({
  name,
  email,
  avatarUrl,
}: {
  email: string;
  avatarUrl?: string | null;
  name?: string | null;
}) => {
  return (
    <SidebarIdentitySummary>
      <Avatar name={name ?? email} url={avatarUrl} size={32} colorfulFallback />
      <SidebarIdentityText>
        <SidebarUserName title={name ?? email}>
          {name ?? email.split("@")[0]}
        </SidebarUserName>
        <AdminBadge />
      </SidebarIdentityText>
    </SidebarIdentitySummary>
  );
};

const UserName = ({
  name,
  email,
}: {
  name?: string | null;
  email?: string;
}) => {
  if (name) {
    return <SidebarUserName title={name}>{name}</SidebarUserName>;
  }

  const fallback = email?.split("@")[0] ?? "";
  return <SidebarUserName title={fallback}>{fallback}</SidebarUserName>;
};

/**
 * Renders the sidebar user widget.
 * @param isCollapsed - When `true`, only the avatar icon is shown; user details appear in the dropdown.
 */
export function UserDropdown({ isCollapsed }: UserDropdownProps) {
  const i18n = useI18n();
  const currentUser = useCurrentUser();
  const relative = useRevalidateCurrentUser();
  const { theme, resolvedTheme, setTheme } = useMyoxusTheme();
  const currentMode: ThemeMode = isThemeMode(theme) ? theme : "system";
  const { trigger: updateUserPreferences } = useMutation({
    mutation: updateUserPreferencesMutation,
  });
  const { mutate } = useSWRConfig();
  const modeRequestIdRef = useRef(0);
  const inFlightBaselineModeRef = useRef<ThemeMode | null>(null);

  useEffect(() => {
    return () => {
      modeRequestIdRef.current += 1;
      inFlightBaselineModeRef.current = null;
    };
  }, []);

  const handleSelectColorMode = useCallback(
    async (nextMode: ThemeMode) => {
      if (nextMode === currentMode) return;
      if (inFlightBaselineModeRef.current === null) {
        inFlightBaselineModeRef.current = currentMode;
      }
      const requestId = ++modeRequestIdRef.current;
      let writeEnded = false;
      const releaseWrite = () => {
        if (!writeEnded) {
          writeEnded = true;
          endColorModeWrite();
        }
      };
      beginColorModeWrite();
      setTheme(nextMode);
      try {
        const result = await updateUserPreferences({
          input: { colorMode: nextMode },
        });
        releaseWrite();
        if (requestId !== modeRequestIdRef.current) return;
        inFlightBaselineModeRef.current = null;
        const updatedPreferences = result?.updatePreferences;
        const updatedMode = updatedPreferences?.effectiveValues?.colorMode;
        if (isThemeMode(updatedMode)) {
          recordServerColorMode(updatedMode);
        }
        await mutate(
          isUserPreferencesCacheKey,
          (current: GetUserPreferencesQuery | undefined) =>
            updatedPreferences
              ? {
                  ...current,
                  currentUser: {
                    ...current?.currentUser,
                    preferences: updatedPreferences,
                  },
                }
              : current,
          { revalidate: true },
        );
      } catch (err) {
        releaseWrite();
        if (requestId !== modeRequestIdRef.current) return;
        const fallbackMode =
          getLatestServerColorMode() ??
          inFlightBaselineModeRef.current ??
          "system";
        inFlightBaselineModeRef.current = null;
        setTheme(fallbackMode);
        void mutate(isUserPreferencesCacheKey);
        notify.error({
          title:
            err instanceof Error && err.message
              ? err.message
              : i18n.t("admin.design.failed-save"),
        });
      } finally {
        releaseWrite();
      }
    },
    [currentMode, i18n, mutate, setTheme, updateUserPreferences],
  );

  const handleLogout = useCallback(() => {
    signOutAdminSession("nav-user-dropdown")
      .then(() => {
        notify.success({ title: i18n.t("admin.auth.logged-out-successfully") });
        window.location.replace(
          buildAdminSignInUrl(
            `${window.location.pathname}${window.location.search}${window.location.hash}`,
          ),
        );
        return relative();
      })
      .catch((err) => {
        notify.error({
          title: i18n.t("admin.auth.failed-to-logout", {
            message: err.message,
          }),
        });
      });
  }, [i18n, relative]);

  const menuItems = (
    <>
      {currentUser ? (
        <UserInfo
          email={currentUser.email}
          name={currentUser.name}
          avatarUrl={currentUser.avatarUrl ?? undefined}
        />
      ) : null}
      <MenuSeparator />
      <MenuSub
        triggerOptions={{
          prefixIcon: resolvedTheme === "dark" ? <MoonIcon /> : <SunIcon />,
          "data-testid": "admin-user-color-mode-trigger",
        }}
        items={COLOR_MODE_OPTIONS.map(({ mode, labelKey }) => (
          <MenuItem
            key={mode}
            checked={currentMode === mode}
            data-testid={`admin-user-color-mode-${mode}`}
            onSelect={() => {
              void handleSelectColorMode(mode);
            }}
          >
            {i18n.t(labelKey)}
          </MenuItem>
        ))}
      >
        {i18n.t("admin.design.mode.label")}
      </MenuSub>
      <MenuItem onSelect={handleLogout}>{i18n.t("admin.auth.logout")}</MenuItem>
    </>
  );

  if (isCollapsed) {
    return (
      <Menu items={menuItems} contentOptions={{ align: "end", side: "right" }}>
        <IconButton
          variant="plain"
          aria-label={i18n.t("admin.nav.user-menu")}
          size="default"
        >
          <Avatar
            name={currentUser?.name ?? currentUser?.email}
            url={currentUser?.avatarUrl}
            size={24}
            colorfulFallback
          />
        </IconButton>
      </Menu>
    );
  }

  return (
    <SidebarUserRow>
      <SidebarUserMain>
        <Avatar
          name={currentUser?.name ?? currentUser?.email}
          url={currentUser?.avatarUrl}
          size={24}
          colorfulFallback
        />
        <UserName name={currentUser?.name} email={currentUser?.email} />
        <AdminBadge />
      </SidebarUserMain>
      <Menu items={menuItems} contentOptions={{ align: "end", side: "right" }}>
        <IconButton
          variant="plain"
          aria-label={i18n.t("admin.nav.user-menu")}
          size="default"
        >
          <MoreVerticalIcon />
        </IconButton>
      </Menu>
    </SidebarUserRow>
  );
}
