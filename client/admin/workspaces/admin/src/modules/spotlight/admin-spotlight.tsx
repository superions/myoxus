// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  ActivityIcon,
  AiIcon,
  BarChart3Icon,
  BookTemplateIcon,
  CloudWorkspaceIcon,
  DatabaseIcon,
  DocsIcon,
  ExportToPdfIcon,
  GitBranchIcon,
  ListChecksIcon,
  OrganizationIcon,
  PaletteIcon,
  ScrollTextIcon,
  SearchIcon,
  ServerCogIcon,
  ShieldCheckIcon,
  TypeIcon,
} from "@myoxus/icons/react";
import {
  createSpotlight,
  Spotlight,
  type SpotlightActionGroupData,
} from "@myoxus/ui-facade";
import { type ReactNode, useEffect, useMemo } from "react";
import { useLocation, useNavigate } from "react-router";

import {
  type AdminSearchIconId,
  buildAdminSearchGroups,
} from "./admin-search-catalog";

/** Dedicated Mantine Spotlight store owned by the Admin shell. */
export const [adminSpotlightStore, adminSpotlight] = createSpotlight();

export function openAdminSpotlight(): void {
  adminSpotlight.open();
}

export function closeAdminSpotlight(): void {
  adminSpotlight.close();
}

export function getSpotlightShortcutHint(): string {
  if (typeof navigator === "undefined") return "Ctrl K";
  const platform = `${navigator.platform ?? ""} ${navigator.userAgent ?? ""}`;
  return /mac|iphone|ipad|ipod/i.test(platform) ? "⌘K" : "Ctrl K";
}

function renderAdminSearchIcon(icon: AdminSearchIconId): ReactNode {
  switch (icon) {
    case "dashboard":
      return <BarChart3Icon aria-hidden="true" />;
    case "system":
      return <ServerCogIcon aria-hidden="true" />;
    case "security":
      return <ShieldCheckIcon aria-hidden="true" />;
    case "organization":
      return <OrganizationIcon aria-hidden="true" />;
    case "audit-log":
      return <ScrollTextIcon aria-hidden="true" />;
    case "workspaces":
      return <CloudWorkspaceIcon aria-hidden="true" />;
    case "storage":
      return <DatabaseIcon aria-hidden="true" />;
    case "templates":
      return <BookTemplateIcon aria-hidden="true" />;
    case "documents":
      return <DocsIcon aria-hidden="true" />;
    case "pdf-export":
      return <ExportToPdfIcon aria-hidden="true" />;
    case "queue":
      return <ListChecksIcon aria-hidden="true" />;
    case "git-sync":
      return <GitBranchIcon aria-hidden="true" />;
    case "performance":
      return <ActivityIcon aria-hidden="true" />;
    case "ai":
      return <AiIcon aria-hidden="true" />;
    case "design":
      return <PaletteIcon aria-hidden="true" />;
    case "typography":
      return <TypeIcon aria-hidden="true" />;
  }
}

/**
 * Global Admin settings search backed by Mantine Spotlight via
 * `@myoxus/ui-facade`. Indexes all 16 Admin routes and their URL-synced tabs
 * using Mantine's native filtering, keyboard navigation, and shortcut handling.
 */
export function AdminSpotlight() {
  const i18n = useI18n();
  const navigate = useNavigate();
  const location = useLocation();

  useEffect(() => {
    adminSpotlight.close();
  }, [location.pathname, location.search]);

  const actions = useMemo<SpotlightActionGroupData[]>(() => {
    const groups = buildAdminSearchGroups((key) => i18n.t(key));
    return groups.map((group) => ({
      group: group.group,
      actions: group.entries.map((entry) => ({
        id: entry.id,
        label: entry.label,
        description: entry.description,
        keywords: [...entry.keywords],
        leftSection: renderAdminSearchIcon(entry.icon),
        onClick: () => {
          void navigate(entry.to);
        },
      })),
    }));
  }, [i18n, navigate]);

  const dialogLabel = i18n.t("admin.spotlight.dialog-label");

  return (
    <Spotlight
      store={adminSpotlightStore}
      actions={actions}
      shortcut={["mod + K"]}
      scrollable
      highlightQuery
      clearQueryOnClose
      closeOnActionTrigger
      nothingFound={i18n.t("admin.spotlight.empty")}
      aria-label={dialogLabel}
      searchProps={{
        leftSection: <SearchIcon aria-hidden="true" />,
        placeholder: i18n.t("admin.spotlight.placeholder"),
        "aria-label": dialogLabel,
      }}
    />
  );
}
