/**
 * Main navigation component rendered inside the left sidebar panel.
 *
 * Groups the 14 canonical Admin routes into four operator-task-oriented
 * sections (Overview & Governance, Content & Design, Integrations,
 * System & Operations). At the bottom, renders the current user dropdown
 * and server version display.
 */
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
  OrganizationIcon,
  PaletteIcon,
  ScrollTextIcon,
  ServerCogIcon,
  ShieldCheckIcon,
} from "@myoxus/icons/react";
import { ROUTES } from "@myoxus/routes";
import {
  SidebarNavFooter,
  SidebarNavList,
  SidebarNavRoot,
  SidebarNavSection,
  SidebarNavSectionDivider,
  SidebarNavSectionLabel,
} from "@myoxus/ui-facade";
import type { ReactNode } from "react";

import { NavItem } from "./nav-item";
import { ServerVersion } from "./server-version";
import { UserDropdown } from "./user-dropdown";

interface NavProps {
  isCollapsed?: boolean;
}

type NavItemConfig = {
  to: string;
  icon: ReactNode;
  labelKey: string;
};

const NAV_ICON_SIZE =
  "calc(var(--mantine-spacing-lg) + var(--mantine-spacing-xs))";

const NAV_SECTIONS: { labelKey: string; items: NavItemConfig[] }[] = [
  {
    labelKey: "admin.nav.group.governance",
    items: [
      {
        to: ROUTES.admin.dashboard,
        icon: <BarChart3Icon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.dashboard",
      },
      {
        to: ROUTES.admin.organization.index,
        icon: <OrganizationIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.organization",
      },
      {
        to: ROUTES.admin.security,
        icon: <ShieldCheckIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.security",
      },
      {
        to: ROUTES.admin.auditLog,
        icon: <ScrollTextIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.audit-log",
      },
    ],
  },
  {
    labelKey: "admin.nav.group.content",
    items: [
      {
        to: ROUTES.admin.workspaces,
        icon: <CloudWorkspaceIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.workspaces",
      },
      {
        to: ROUTES.admin.documents,
        icon: <DocsIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.documents",
      },
      {
        to: ROUTES.admin.templates,
        icon: <BookTemplateIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.templates",
      },
      {
        to: ROUTES.admin.pdfExport,
        icon: <ExportToPdfIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.pdf-export",
      },
      {
        to: ROUTES.admin.design,
        icon: <PaletteIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.design",
      },
    ],
  },
  {
    labelKey: "admin.nav.group.integrations",
    items: [
      {
        to: ROUTES.admin.ai,
        icon: <AiIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.ai",
      },
      {
        to: ROUTES.admin.gitSync,
        icon: <GitBranchIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.git-sync",
      },
    ],
  },
  {
    labelKey: "admin.nav.group.operations",
    items: [
      {
        to: ROUTES.admin.system,
        icon: <ServerCogIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.system",
      },
      {
        to: ROUTES.admin.performance,
        icon: <ActivityIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.performance",
      },
      {
        to: ROUTES.admin.storage,
        icon: <DatabaseIcon size={NAV_ICON_SIZE} />,
        labelKey: "admin.nav.storage",
      },
    ],
  },
];

/**
 * Sidebar navigation list.
 * @param isCollapsed - When `true`, nav items render icon-only (no labels).
 */
export function Nav({ isCollapsed = false }: NavProps) {
  const i18n = useI18n();

  return (
    <SidebarNavRoot collapsed={isCollapsed}>
      <SidebarNavList collapsed={isCollapsed}>
        {NAV_SECTIONS.map((section, sectionIndex) => (
          <SidebarNavSection key={section.labelKey} collapsed={isCollapsed}>
            {sectionIndex > 0 ? (
              <SidebarNavSectionDivider collapsed={isCollapsed} />
            ) : null}
            {isCollapsed ? null : (
              <SidebarNavSectionLabel>
                {i18n.t(section.labelKey as never)}
              </SidebarNavSectionLabel>
            )}
            {section.items.map((item) => (
              <NavItem
                key={item.to}
                to={item.to}
                icon={item.icon}
                label={i18n.t(item.labelKey as never)}
                isCollapsed={isCollapsed}
              />
            ))}
          </SidebarNavSection>
        ))}
      </SidebarNavList>
      <SidebarNavFooter collapsed={isCollapsed}>
        <UserDropdown isCollapsed={isCollapsed} />
        {isCollapsed ? null : <ServerVersion />}
      </SidebarNavFooter>
    </SidebarNavRoot>
  );
}
