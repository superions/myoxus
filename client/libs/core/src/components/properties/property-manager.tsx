// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import type { DocCustomPropertyInfo } from "@myoxus/core/modules/db";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { WorkspacePropertyService } from "@myoxus/core/modules/workspace-property";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import { Trans, useI18n } from "@myoxus/i18n";
import {
  DeleteIcon,
  InvisibleIcon,
  MoreHorizontalIcon,
  ViewIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Box,
  IconButton,
  Input,
  Menu,
  MenuDetailRow,
  MenuInlineText,
  MenuItem,
  MenuPanel,
  MenuSeparator,
  PropertyName,
  PropertyRoot,
  PropertyValue,
  PropertyVisibilityContent,
  SurfaceListItemIcon,
  SurfaceListMeta,
  Tooltip,
  useConfirmModal,
  useDraggable,
  useDropTarget,
} from "@myoxus/ui-facade";
import { type HTMLAttributes, useCallback, useEffect, useState } from "react";

import {
  isSupportedWorkspacePropertyType,
  WorkspacePropertyTypes,
} from "../workspace-property-types";
import { WorkspacePropertyName } from "./property-controls";
import {
  WorkspacePropertyIcon,
  WorkspacePropertyIconSelector,
} from "./property-icons";

type VisibilityMode = "always-show" | "hide-when-empty" | "always-hide";

const VISIBILITY_CATALOG: readonly {
  mode: VisibilityMode;
  glyph: typeof ViewIcon;
  i18nKey:
    | "com.myoxus.page-properties.property.always-show"
    | "com.myoxus.page-properties.property.hide-when-empty"
    | "com.myoxus.page-properties.property.always-hide";
}[] = [
  {
    glyph: ViewIcon,
    i18nKey: "com.myoxus.page-properties.property.always-show",
    mode: "always-show",
  },
  {
    glyph: InvisibleIcon,
    i18nKey: "com.myoxus.page-properties.property.hide-when-empty",
    mode: "hide-when-empty",
  },
  {
    glyph: InvisibleIcon,
    i18nKey: "com.myoxus.page-properties.property.always-hide",
    mode: "always-hide",
  },
];

function resolveVisibilityOption(show: DocCustomPropertyInfo["show"]) {
  return (
    VISIBILITY_CATALOG.find((entry) => entry.mode === show) ??
    VISIBILITY_CATALOG[0]
  );
}

export interface EditWorkspacePropertyMenuItemsProps {
  propertyId: string;
  readonly?: boolean;
  onPropertyInfoChange?: (
    field: keyof DocCustomPropertyInfo,
    value: string,
  ) => void;
}

export function EditWorkspacePropertyMenuItems({
  onPropertyInfoChange,
  propertyId,
  readonly,
}: EditWorkspacePropertyMenuItemsProps) {
  const i18n = useI18n();
  const propertyService = useService(WorkspacePropertyService);
  const confirmModal = useConfirmModal();
  const propertyRecord = useLiveData(propertyService.propertyInfo$(propertyId));
  const persistedName = propertyRecord?.name ?? "";
  const [draftTitle, setDraftTitle] = useState(persistedName);

  // Keep draft synchronized with remote/LiveData updates.
  useEffect(() => {
    setDraftTitle(persistedName);
  }, [persistedName]);

  const applyField = useCallback(
    (field: keyof DocCustomPropertyInfo, nextValue: string) => {
      propertyService.updatePropertyInfo(propertyId, { [field]: nextValue });
      onPropertyInfoChange?.(field, nextValue);
    },
    [onPropertyInfoChange, propertyId, propertyService],
  );

  const commitTitleIfChanged = useCallback(
    (candidate: string) => {
      if (candidate === persistedName) return;
      applyField("name", candidate);
    },
    [applyField, persistedName],
  );

  const propertyType = propertyRecord?.type;
  if (
    !propertyRecord ||
    !isSupportedWorkspacePropertyType(propertyType) ||
    propertyType === "unknown"
  ) {
    return null;
  }

  const descriptor = WorkspacePropertyTypes[propertyType];
  const propertyDisplayName = propertyRecord.name || i18n.t(descriptor.name);
  const currentVisibility = resolveVisibilityOption(propertyRecord.show).mode;
  const renameLocked = descriptor.renameable === false || Boolean(readonly);
  const rowDensity = BUILD_CONFIG.isMobileEdition ? "spacious" : "default";

  const requestPropertyDeletion = () => {
    confirmModal.openConfirmModal({
      cancelText: i18n["Cancel"](),
      confirmButtonOptions: { variant: "error" },
      confirmText: i18n["Confirm"](),
      description: (
        <Trans
          components={{ 1: <strong /> }}
          i18nKey="com.myoxus.settings.workspace.properties.delete-property-desc"
          values={{ name: propertyDisplayName }}
        />
      ),
      onConfirm: () => propertyService.removeProperty(propertyId),
      title: i18n["com.myoxus.settings.workspace.properties.delete-property"](),
    });
  };

  return (
    <MenuPanel panelWidth="wide">
      <MenuDetailRow
        data-testid="edit-property-menu-item"
        density={rowDensity}
        justify="start"
        panelWidth="wide"
      >
        <WorkspacePropertyIconSelector
          onSelectedChange={(nextIcon) => applyField("icon", nextIcon)}
          propertyInfo={propertyRecord}
          readonly={readonly}
        />
        {renameLocked ? (
          <MenuInlineText>{propertyDisplayName}</MenuInlineText>
        ) : (
          <Input
            onBlur={() => commitTitleIfChanged(draftTitle)}
            onChange={setDraftTitle}
            onKeyDown={(keyboardEvent) => {
              if (keyboardEvent.key !== "Escape") {
                keyboardEvent.stopPropagation();
              }
              if (keyboardEvent.key === "Enter") {
                keyboardEvent.preventDefault();
                commitTitleIfChanged(draftTitle);
              }
            }}
            placeholder={
              propertyRecord.name ? i18n["unnamed"]() : i18n.t(descriptor.name)
            }
            size="large"
            value={draftTitle}
          />
        )}
      </MenuDetailRow>
      <MenuDetailRow
        density={rowDensity}
        panelWidth="wide"
        right={
          <MenuInlineText
            prefixIcon={<WorkspacePropertyIcon propertyInfo={propertyRecord} />}
            tone="secondary"
          >
            {i18n[`com.myoxus.page-properties.property.${propertyType}`]()}
          </MenuInlineText>
        }
      >
        {i18n["com.myoxus.page-properties.create-property.menu.header"]()}
      </MenuDetailRow>
      <MenuSeparator />
      {VISIBILITY_CATALOG.map((option) => {
        const Glyph = option.glyph;
        return (
          <MenuItem
            key={option.mode}
            data-property-visibility={option.mode}
            disabled={readonly}
            onClick={(clickEvent) => {
              clickEvent.preventDefault();
              if (!readonly) {
                applyField("show", option.mode);
              }
            }}
            prefixIcon={<Glyph />}
            selected={currentVisibility === option.mode}
          >
            {i18n[option.i18nKey]()}
          </MenuItem>
        );
      })}
      <MenuSeparator />
      <MenuItem
        disabled={readonly}
        onClick={requestPropertyDeletion}
        prefixIcon={<DeleteIcon />}
        type="danger"
      >
        {i18n["com.myoxus.settings.workspace.properties.delete-property"]()}
      </MenuItem>
    </MenuPanel>
  );
}

function usePropertyReorderRefs(propertyId: string, canReorder: boolean) {
  const workspaceId = useService(WorkspaceService).workspace.id;
  const propertyService = useService(WorkspacePropertyService);

  const { dragRef } = useDraggable<MyoxusDNDData>(
    () => ({
      canDrag: canReorder,
      data: {
        entity: { id: propertyId, type: "custom-property" },
        from: { at: "doc-property:manager", workspaceId },
      },
    }),
    [canReorder, propertyId, workspaceId],
  );

  const { closestEdge, dropTargetRef } = useDropTarget<MyoxusDNDData>(
    () => ({
      canDrop: ({ source }) =>
        canReorder &&
        source.data.from?.at === "doc-property:manager" &&
        source.data.from?.workspaceId === workspaceId &&
        source.data.entity?.type === "custom-property" &&
        source.data.entity.id !== propertyId,
      closestEdge: {
        allowedEdges: ["top", "bottom"],
      },
      isSticky: true,
      onDrop: ({ closestEdge: dropEdge, source }) => {
        if (dropEdge !== "bottom" && dropEdge !== "top") return;
        const movedId = source.data.entity?.id;
        if (!movedId || movedId === propertyId) return;
        const placement = dropEdge === "bottom" ? "after" : "before";
        propertyService.updatePropertyInfo(movedId, {
          index: propertyService.indexAt(placement, propertyId),
        });
      },
    }),
    [canReorder, propertyId, propertyService, workspaceId],
  );

  const attachRef = useCallback(
    (element: HTMLDivElement | null) => {
      dragRef.current = element;
      dropTargetRef.current = element;
    },
    [dragRef, dropTargetRef],
  );

  return { attachRef, closestEdge };
}

type PropertyRowChangeCallback = (
  record: DocCustomPropertyInfo,
  field: keyof DocCustomPropertyInfo,
  value: string,
) => void;

function WorkspacePropertyRow({
  initiallyOpen,
  onChange,
  record,
}: {
  record: DocCustomPropertyInfo;
  initiallyOpen: boolean;
  onChange?: PropertyRowChangeCallback;
}) {
  const i18n = useI18n();
  const canUpdate = useGuard("Workspace_Properties_Update");
  const [opened, setOpened] = useState(initiallyOpen);
  const { attachRef, closestEdge } = usePropertyReorderRefs(
    record.id,
    canUpdate,
  );

  const descriptor = isSupportedWorkspacePropertyType(record.type)
    ? WorkspacePropertyTypes[record.type]
    : undefined;
  const accessibleName =
    record.name ||
    (descriptor?.name ? i18n.t(descriptor.name) : i18n["unnamed"]());
  const visibility = resolveVisibilityOption(record.show);
  const VisibilityGlyph = visibility.glyph;
  const visibilityText = i18n[visibility.i18nKey]();

  return (
    <Tooltip
      content={i18n.t(descriptor?.description || record.type)}
      side="left"
    >
      <PropertyRoot
        ref={attachRef}
        data-myoxus-ui-role="settings-row"
        data-testid="doc-property-manager-item"
        dropIndicatorEdge={closestEdge}
        layout="compact-row"
        onClick={() => setOpened(true)}
      >
        <PropertyName
          icon={<WorkspacePropertyIcon propertyInfo={record} />}
          name={<WorkspacePropertyName propertyInfo={record} />}
        />
        <PropertyValue hoverable={false} readonly={!canUpdate}>
          <SurfaceListMeta layout="row-cluster">
            <SurfaceListItemIcon
              aria-label={visibilityText}
              data-myoxus-ui-role="sidebar-property-visibility-state"
              data-property-visibility={visibility.mode}
              role="img"
              size="sm"
              title={visibilityText}
              tone="tertiary"
            >
              <VisibilityGlyph aria-hidden="true" />
            </SurfaceListItemIcon>
            <Menu
              items={
                <EditWorkspacePropertyMenuItems
                  onPropertyInfoChange={(field, value) =>
                    onChange?.(record, field, value)
                  }
                  propertyId={record.id}
                  readonly={!canUpdate}
                />
              }
              rootOptions={{
                modal: true,
                onOpenChange: setOpened,
                open: opened,
              }}
            >
              <IconButton
                aria-label={accessibleName}
                data-myoxus-ui-role="button:icon-only:property-manager"
                icon={<MoreHorizontalIcon />}
              />
            </Menu>
          </SurfaceListMeta>
        </PropertyValue>
      </PropertyRoot>
    </Tooltip>
  );
}

export interface WorkspacePropertyManagerProps extends HTMLAttributes<HTMLDivElement> {
  defaultOpenEditMenuPropertyId?: string;
  onPropertyInfoChange?: PropertyRowChangeCallback;
}

/** Reorderable list of custom workspace properties with inline edit menus. */
export function WorkspacePropertyManager({
  className,
  defaultOpenEditMenuPropertyId,
  onPropertyInfoChange,
  ...containerProps
}: WorkspacePropertyManagerProps) {
  const properties = useLiveData(
    useService(WorkspacePropertyService).sortedProperties$,
  );

  return (
    <Box {...containerProps} className={className}>
      <PropertyVisibilityContent collapsible={false}>
        {properties.map((record) => (
          <WorkspacePropertyRow
            key={record.id}
            initiallyOpen={defaultOpenEditMenuPropertyId === record.id}
            onChange={onPropertyInfoChange}
            record={record}
          />
        ))}
      </PropertyVisibilityContent>
    </Box>
  );
}
