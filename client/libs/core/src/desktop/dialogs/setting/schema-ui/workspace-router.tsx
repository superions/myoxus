// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WorkspaceSettingTab } from "@myoxus/core/modules/dialogs/constant";
import { FeatureFlagService } from "@myoxus/core/modules/feature-flag";
import { WorkspacePermissionService } from "@myoxus/core/modules/permissions";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { EmbeddingSettings } from "@myoxus/core/modules/workspace-indexer-embedding/view/embedding-settings";
import { useI18n } from "@myoxus/i18n";
import {
  CollaborationIcon,
  ExportToPdfIcon,
  IntegrationsIcon,
  PageIcon,
  PropertyIcon,
  SaveIcon,
  SettingsIcon,
  SparklesIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import type { ReactElement } from "react";
import { useMemo } from "react";

import type { SettingSidebarItem } from "../types";
import { WorkspaceDocumentsSettings } from "../workspace-setting/documents";
import { IntegrationSetting } from "../workspace-setting/integration";
import { WorkspaceOrganizationSettings } from "../workspace-setting/organization";
import { WorkspacePdfExportSettings } from "../workspace-setting/pdf-export";
import { MembersPanel } from "./workspace-members";
import { WorkspaceSettingDetail } from "./workspace-preferences";
import { WorkspaceSettingStorage } from "./workspace-storage";

interface TabRuleContext {
  readonly isServer: boolean;
  readonly isOwnerOrAdmin: boolean;
  readonly enableAi: boolean;
}

type WorkspaceTabDescriptor = {
  readonly id: WorkspaceSettingTab;
  readonly i18nKey: string;
  readonly renderIcon: () => ReactElement;
  readonly testId: string;
  readonly visible?: (ctx: TabRuleContext) => boolean;
};

const WORKSPACE_TAB_REGISTRY: readonly WorkspaceTabDescriptor[] = [
  {
    id: "workspace:preference",
    i18nKey: "com.myoxus.settings.workspace.preferences",
    renderIcon: () => <SettingsIcon />,
    testId: "workspace-setting:preference",
  },
  {
    id: "workspace:documents",
    i18nKey: "com.myoxus.settings.workspace.documents",
    renderIcon: () => <PageIcon />,
    testId: "workspace-setting:documents",
  },
  {
    id: "workspace:members",
    i18nKey: "Members",
    renderIcon: () => <CollaborationIcon />,
    testId: "workspace-setting:members",
  },
  {
    id: "workspace:storage",
    i18nKey: "Storage",
    renderIcon: () => <SaveIcon />,
    testId: "workspace-setting:storage",
  },
  {
    id: "workspace:integrations",
    i18nKey: "com.myoxus.integration.integrations",
    renderIcon: () => <IntegrationsIcon />,
    testId: "workspace-setting:integrations",
    visible: (ctx) => ctx.isServer,
  },
  {
    id: "workspace:pdf-export",
    i18nKey: "com.myoxus.settings.workspace.pdf-export",
    renderIcon: () => <ExportToPdfIcon />,
    testId: "workspace-setting:pdf-export",
    visible: (ctx) => ctx.isServer && ctx.isOwnerOrAdmin,
  },
  {
    id: "workspace:organization",
    i18nKey: "com.myoxus.settings.workspace.organization.sidebar",
    renderIcon: () => <PropertyIcon />,
    testId: "workspace-setting:organization",
    visible: (ctx) => ctx.isServer && ctx.isOwnerOrAdmin,
  },
  {
    id: "workspace:embedding",
    i18nKey: "com.myoxus.settings.workspace.indexer-embedding.embedding.title",
    renderIcon: () => <SparklesIcon />,
    testId: "workspace-setting:embedding",
    visible: (ctx) => ctx.isServer && ctx.enableAi,
  },
];

type PanelRenderer = (props: { onCloseSetting: () => void }) => ReactElement;

const WORKSPACE_PANELS: Partial<Record<WorkspaceSettingTab, PanelRenderer>> = {
  "workspace:preference": ({ onCloseSetting }) => (
    <WorkspaceSettingDetail onCloseSetting={onCloseSetting} />
  ),
  "workspace:documents": () => <WorkspaceDocumentsSettings />,
  "workspace:properties": () => <WorkspaceDocumentsSettings />,
  "workspace:members": ({ onCloseSetting }) => (
    <MembersPanel onCloseSetting={onCloseSetting} />
  ),
  "workspace:integrations": () => <IntegrationSetting />,
  "workspace:storage": ({ onCloseSetting }) => (
    <WorkspaceSettingStorage onCloseSetting={onCloseSetting} />
  ),
  "workspace:pdf-export": () => <WorkspacePdfExportSettings />,
  "workspace:embedding": () => <EmbeddingSettings />,
  "workspace:organization": () => <WorkspaceOrganizationSettings />,
};

/** Resolves the active workspace settings panel for desktop and mobile shells. */
export function WorkspaceSetting({
  activeTab,
  onCloseSetting,
}: {
  activeTab: WorkspaceSettingTab;
  onCloseSetting: () => void;
}) {
  const renderPanel = WORKSPACE_PANELS[activeTab];
  return renderPanel ? renderPanel({ onCloseSetting }) : null;
}

/** Evaluates visible workspace setting tabs from the declarative `WORKSPACE_TAB_REGISTRY`. */
export function useWorkspaceSettingList(): SettingSidebarItem<WorkspaceSettingTab>[] {
  const i18n = useI18n();
  const ws = useService(WorkspaceService).workspace;
  const perms = useService(WorkspacePermissionService).permission;
  const flags = useService(FeatureFlagService).flags;

  const isOwnerOrAdmin = Boolean(useLiveData(perms.isOwnerOrAdmin$));
  const enableAi = Boolean(useLiveData(flags.enable_ai.$));
  const isServer = ws.flavour !== "local";

  return useMemo(() => {
    const ctx: TabRuleContext = { isServer, isOwnerOrAdmin, enableAi };
    const dict = i18n as unknown as Record<string, (() => string) | undefined>;
    return WORKSPACE_TAB_REGISTRY.filter(
      (entry) => !entry.visible || entry.visible(ctx),
    ).map((entry) => ({
      key: entry.id,
      title: dict[entry.i18nKey]?.() ?? entry.i18nKey,
      icon: entry.renderIcon(),
      testId: entry.testId,
    }));
  }, [enableAi, i18n, isOwnerOrAdmin, isServer]);
}
