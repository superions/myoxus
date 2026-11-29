// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DocCustomPropertyInfo } from "@myoxus/core/modules/db";
import { useI18n } from "@myoxus/i18n";
import * as IconPack from "@myoxus/icons/react";
import {
  IconButton,
  Menu,
  MenuScrollableSection,
  MenuSectionLabel,
  SimpleGrid,
} from "@myoxus/ui-facade";
import type { ComponentType, SVGProps } from "react";

import {
  isSupportedWorkspacePropertyType,
  WorkspacePropertyTypes,
} from "../workspace-property-types";

type SvgIconComponent = ComponentType<SVGProps<SVGSVGElement>>;

/** Persisted workspace custom-property icon identifiers in catalog order. */
export const WorkspacePropertyIconNames = [
  "ai",
  "email",
  "text",
  "dateTime",
  "keyboard",
  "pen",
  "account",
  "embedWeb",
  "layer",
  "pin",
  "appearance",
  "eraser",
  "layout",
  "presentation",
  "bookmark",
  "exportToHtml",
  "lightMode",
  "progress",
  "bulletedList",
  "exportToMarkdown",
  "link",
  "publish",
  "camera",
  "exportToPdf",
  "linkedEdgeless",
  "quote",
  "checkBoxCheckLinear",
  "exportToPng",
  "linkedPage",
  "save",
  "cloudWorkspace",
  "exportToSvg",
  "localData",
  "shape",
  "code",
  "favorite",
  "localWorkspace",
  "style",
  "codeBlock",
  "file",
  "lock",
  "tag",
  "collaboration",
  "folder",
  "multiSelect",
  "tags",
  "colorPicker",
  "frame",
  "new",
  "today",
  "contactWithUs",
  "grid",
  "now",
  "upgrade",
  "darkMode",
  "grouping",
  "number",
  "userGuide",
  "databaseKanbanView",
  "image",
  "numberedList",
  "view",
  "databaseListView",
  "inbox",
  "other",
  "viewLayers",
  "databaseTableView",
  "info",
  "page",
  "attachment",
  "delete",
  "issue",
  "paste",
  "heartbreak",
  "edgeless",
  "journal",
  "payment",
  "member",
] as const;

export type WorkspacePropertyIconName =
  (typeof WorkspacePropertyIconNames)[number];

const ALLOWED_ICON_SET = new Set<string>(WorkspacePropertyIconNames);

const ICON_COMPONENTS = new Map<WorkspacePropertyIconName, SvgIconComponent>(
  WorkspacePropertyIconNames.flatMap((key) => {
    const symbolName = `${key[0]?.toUpperCase() ?? ""}${key.slice(1)}Icon`;
    const candidate = (IconPack as Record<string, unknown>)[symbolName];
    return typeof candidate === "function" || typeof candidate === "object"
      ? ([[key, candidate as SvgIconComponent]] as const)
      : [];
  }),
);

export function iconNameToComponent(
  name: WorkspacePropertyIconName,
): SvgIconComponent {
  const component = ALLOWED_ICON_SET.has(name)
    ? ICON_COMPONENTS.get(name)
    : undefined;
  if (!component) {
    throw new Error(`Unsupported workspace property icon: ${name}`);
  }
  return component;
}

function resolvePropertyGlyph(
  property: DocCustomPropertyInfo,
): SvgIconComponent {
  if (property.icon && ALLOWED_ICON_SET.has(property.icon)) {
    return iconNameToComponent(property.icon as WorkspacePropertyIconName);
  }
  if (isSupportedWorkspacePropertyType(property.type)) {
    return WorkspacePropertyTypes[property.type].icon;
  }
  return WorkspacePropertyTypes.text.icon;
}

export interface WorkspacePropertyIconProps extends SVGProps<SVGSVGElement> {
  propertyInfo: DocCustomPropertyInfo;
}

export function WorkspacePropertyIcon({
  propertyInfo,
  ...rest
}: WorkspacePropertyIconProps) {
  const Glyph = resolvePropertyGlyph(propertyInfo);
  return <Glyph {...rest} />;
}

export interface WorkspacePropertyIconSelectorProps {
  propertyInfo: DocCustomPropertyInfo;
  readonly?: boolean;
  onSelectedChange: (icon: WorkspacePropertyIconName) => void;
}

function PropertyIconGrid({
  currentIcon,
  onPick,
}: {
  currentIcon?: string | null;
  onPick: (icon: WorkspacePropertyIconName) => void;
}) {
  return (
    <MenuScrollableSection maxHeight="default">
      <SimpleGrid cols={6} p="xs" spacing="xs">
        {WorkspacePropertyIconNames.map((iconId) => {
          const Glyph = iconNameToComponent(iconId);
          const isCurrent = iconId === currentIcon;
          return (
            <IconButton
              key={iconId}
              aria-label={iconId}
              aria-pressed={isCurrent}
              data-name={iconId}
              icon={<Glyph />}
              onClick={() => onPick(iconId)}
              variant={isCurrent ? "primary" : "plain"}
            />
          );
        })}
      </SimpleGrid>
    </MenuScrollableSection>
  );
}

/** Icon picker popover for custom workspace property metadata. */
export function WorkspacePropertyIconSelector({
  onSelectedChange,
  propertyInfo,
  readonly,
}: WorkspacePropertyIconSelectorProps) {
  const i18n = useI18n();
  const triggerButton = (
    <IconButton
      aria-label={propertyInfo.name || propertyInfo.type}
      data-myoxus-ui-role="button:icon-only:property-icon-selector"
      disabled={readonly}
      icon={<WorkspacePropertyIcon propertyInfo={propertyInfo} />}
    />
  );

  if (readonly) {
    return triggerButton;
  }

  return (
    <Menu
      contentOptions={{ panelWidth: "display" }}
      items={
        <>
          <MenuSectionLabel>
            {i18n["com.myoxus.page-properties.icons"]()}
          </MenuSectionLabel>
          <PropertyIconGrid
            currentIcon={propertyInfo.icon}
            onPick={onSelectedChange}
          />
        </>
      }
    >
      {triggerButton}
    </Menu>
  );
}
