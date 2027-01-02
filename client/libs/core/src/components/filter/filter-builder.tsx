// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { FilterParams } from "@myoxus/core/modules/collection-rules";
import { WorkspacePropertyService } from "@myoxus/core/modules/workspace-property";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowLeftBigIcon,
  CloseIcon,
  CloudWorkspaceIcon,
  FavoriteIcon,
  PlusIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Box,
  Button,
  FilterBar,
  FilterChip,
  IconButton,
  Menu,
  MenuDetailRow,
  MenuInlineText,
  MenuItem,
  MenuScrollableSection,
  MenuSeparator,
} from "@myoxus/ui-facade";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { generateExplorerPropertyList } from "../explorer/pages-view/explorer-model";
import { WorkspacePropertyIcon, WorkspacePropertyName } from "../properties";
import {
  isSupportedWorkspacePropertyType,
  WorkspacePropertyTypes,
} from "../workspace-property-types";
import {
  PropertyFilterCondition,
  SystemFilterCondition,
  UnknownFilterCondition,
} from "./filter-conditions";

interface QuickFilterPreset {
  id: string;
  role?: string;
  renderIcon: () => ReactNode;
  params: FilterParams;
  labelKey: "Favorited" | "com.myoxus.filter.is-public";
}

const PINNED_FILTER_PRESETS: readonly QuickFilterPreset[] = [
  {
    id: "preset:favorite",
    labelKey: "Favorited",
    params: { key: "favorite", method: "is", type: "system", value: "true" },
    renderIcon: () => <FavoriteIcon />,
    role: "filter-menu-favorite-option",
  },
  {
    id: "preset:shared",
    labelKey: "com.myoxus.filter.is-public",
    params: { key: "shared", method: "is", type: "system", value: "true" },
    renderIcon: () => <CloudWorkspaceIcon />,
  },
];

interface ResolvedFilterOption {
  id: string;
  icon: ReactNode;
  label: ReactNode;
  params: FilterParams;
}

export interface AddFilterMenuProps {
  onAdd: (params: FilterParams) => void;
  onBack?: () => void;
  includeAllPagesOnly?: boolean;
}

/** Data-driven menu for selecting a system or custom-property filter condition. */
export function AddFilterMenu({
  includeAllPagesOnly,
  onAdd,
  onBack,
}: AddFilterMenuProps) {
  const i18n = useI18n();
  const workspaceProps = useLiveData(
    useService(WorkspacePropertyService).sortedProperties$,
  );

  const dynamicOptions = useMemo<ResolvedFilterOption[]>(() => {
    const entries = generateExplorerPropertyList(workspaceProps, {
      includeAllPagesOnly,
    });
    const list: ResolvedFilterOption[] = [];
    for (const entry of entries) {
      if (entry.systemProperty) {
        const template = entry.systemProperty.defaultFilter;
        if (!template) continue;
        const Glyph = entry.systemProperty.icon;
        list.push({
          icon: <Glyph />,
          id: `sys:${entry.systemProperty.type}`,
          label: i18n.t(entry.systemProperty.name),
          params: {
            ...template,
            key: entry.systemProperty.type,
            type: "system",
          },
        });
      } else if (
        entry.workspaceProperty &&
        isSupportedWorkspacePropertyType(entry.workspaceProperty.type)
      ) {
        const template =
          WorkspacePropertyTypes[entry.workspaceProperty.type]?.defaultFilter;
        if (!template) continue;
        list.push({
          icon: (
            <WorkspacePropertyIcon propertyInfo={entry.workspaceProperty} />
          ),
          id: `prop:${entry.workspaceProperty.id}`,
          label: (
            <WorkspacePropertyName propertyInfo={entry.workspaceProperty} />
          ),
          params: {
            ...template,
            key: entry.workspaceProperty.id,
            type: "property",
          },
        });
      }
    }
    return list;
  }, [i18n, includeAllPagesOnly, workspaceProps]);

  return (
    <Box miw="min(16.5rem, calc(100vw - 2rem))">
      <MenuDetailRow data-myoxus-ui-role="filter-menu-header" justify="start">
        {onBack ? (
          <IconButton
            aria-label={i18n["common.back"]()}
            icon={<ArrowLeftBigIcon />}
            onClick={onBack}
          />
        ) : null}
        <MenuInlineText truncate={false}>
          {i18n["com.myoxus.filter"]()}
        </MenuInlineText>
      </MenuDetailRow>
      <MenuSeparator />
      {PINNED_FILTER_PRESETS.map((preset) => (
        <MenuItem
          key={preset.id}
          data-myoxus-ui-role={preset.role}
          onClick={() => onAdd(preset.params)}
          prefixIcon={preset.renderIcon()}
        >
          {i18n[preset.labelKey]()}
        </MenuItem>
      ))}
      <MenuScrollableSection
        data-myoxus-ui-role="filter-menu-options"
        maxHeight="22rem"
        style={{ paddingBottom: "var(--mantine-spacing-lg)" }}
      >
        {dynamicOptions.map((option) => (
          <MenuItem
            key={option.id}
            onClick={() => onAdd(option.params)}
            prefixIcon={option.icon}
          >
            {option.label}
          </MenuItem>
        ))}
      </MenuScrollableSection>
    </Box>
  );
}

export interface AddFilterProps {
  onAdd: (params: FilterParams) => void;
  variant?: "icon-button" | "button";
  includeAllPagesOnly?: boolean;
}

export function AddFilter({
  includeAllPagesOnly,
  onAdd,
  variant = "icon-button",
}: AddFilterProps) {
  const i18n = useI18n();
  const triggerText = i18n["com.myoxus.filter.add-filter"]();
  const trigger =
    variant === "button" ? (
      <Button prefix={<PlusIcon />}>{triggerText}</Button>
    ) : (
      <IconButton aria-label={triggerText} icon={<PlusIcon />} />
    );

  return (
    <Menu
      contentOptions={{
        align: "start",
        panelWidth: "default",
        style: { minWidth: "min(16.5rem, calc(100vw - 2rem))" },
      }}
      items={
        <AddFilterMenu
          includeAllPagesOnly={includeAllPagesOnly}
          onAdd={onAdd}
        />
      }
    >
      {trigger}
    </Menu>
  );
}

export interface FilterProps {
  filter: FilterParams;
  isDraft?: boolean;
  onDraftCompleted?: () => void;
  onDelete: () => void;
  onChange: (filter: FilterParams) => void;
}

const CONDITION_BY_TYPE = {
  property: PropertyFilterCondition,
  system: SystemFilterCondition,
} as const;

export function Filter({
  filter,
  isDraft,
  onChange,
  onDelete,
  onDraftCompleted,
}: FilterProps) {
  const Renderer =
    CONDITION_BY_TYPE[filter.type as keyof typeof CONDITION_BY_TYPE] ??
    UnknownFilterCondition;

  return (
    <FilterChip data-type={filter.type} draft={isDraft}>
      <Renderer
        filter={filter}
        isDraft={isDraft}
        onChange={onChange}
        onDraftCompleted={onDraftCompleted}
      />
      <IconButton
        aria-label="Remove filter"
        icon={<CloseIcon />}
        onClick={onDelete}
      />
    </FilterChip>
  );
}

export interface FiltersProps {
  filters: FilterParams[];
  className?: string;
  onChange?: (filters: FilterParams[]) => void;
  onPreviewChange?: (filters: FilterParams[]) => void;
  defaultDraftFilter?: FilterParams | null;
  includeAllPagesOnly?: boolean;
}

export function Filters({
  className,
  defaultDraftFilter,
  filters,
  includeAllPagesOnly,
  onChange,
  onPreviewChange,
}: FiltersProps) {
  const [pendingDraft, setPendingDraft] = useState<FilterParams | null>(
    defaultDraftFilter ?? null,
  );
  const latestDraft = useRef<FilterParams | null>(pendingDraft);
  const openTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const onPreviewChangeRef = useRef(onPreviewChange);
  onPreviewChangeRef.current = onPreviewChange;

  const assignDraft = useCallback((next: FilterParams | null) => {
    latestDraft.current = next;
    setPendingDraft(next);
  }, []);

  // Store callback props in refs so inline handlers passed by callers such as
  // `/all` do not re-trigger preview emissions and cause a React #185 loop.
  useEffect(() => {
    onPreviewChangeRef.current?.(
      pendingDraft ? [...filters, pendingDraft] : filters,
    );
  }, [filters, pendingDraft]);

  useEffect(() => {
    return () => {
      if (openTimer.current !== null) {
        clearTimeout(openTimer.current);
      }
    };
  }, []);

  const scheduleDraft = useCallback(
    (candidate: FilterParams) => {
      if (openTimer.current !== null) {
        clearTimeout(openTimer.current);
      }
      // Wait for the AddFilter menu to dismiss before opening the draft value menu.
      openTimer.current = setTimeout(() => {
        openTimer.current = null;
        assignDraft(candidate);
      }, 50);
    },
    [assignDraft],
  );

  const finalizeDraft = useCallback(() => {
    const active = latestDraft.current;
    if (!active) return;
    assignDraft(null);
    onChangeRef.current?.([...filters, active]);
  }, [assignDraft, filters]);

  const replaceAt = (targetIndex: number, nextValue: FilterParams) => {
    onChange?.(
      filters.map((entry, idx) => (idx === targetIndex ? nextValue : entry)),
    );
  };

  const removeAt = (targetIndex: number) => {
    onChange?.(filters.filter((_, idx) => idx !== targetIndex));
  };

  const showExpandedTrigger = filters.length === 0 && pendingDraft === null;

  return (
    <FilterBar className={className}>
      {filters.map((entry, idx) => (
        <Filter
          key={`${entry.type}:${entry.key}:${idx}`}
          filter={entry}
          onChange={(updated) => replaceAt(idx, updated)}
          onDelete={() => removeAt(idx)}
        />
      ))}
      {pendingDraft ? (
        <Filter
          filter={pendingDraft}
          isDraft
          onChange={assignDraft}
          onDelete={() => assignDraft(null)}
          onDraftCompleted={finalizeDraft}
        />
      ) : null}
      <AddFilter
        includeAllPagesOnly={includeAllPagesOnly}
        onAdd={scheduleDraft}
        variant={showExpandedTrigger ? "button" : "icon-button"}
      />
    </FilterBar>
  );
}
