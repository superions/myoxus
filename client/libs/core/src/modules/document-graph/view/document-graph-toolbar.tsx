// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  DocumentGraphDirection,
  type DocumentGraphMetadataFilterInput,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { FilterIcon, NetworkIcon, RightSidebarIcon } from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Divider,
  Group,
  Menu,
  MenuItem,
  MenuPanel,
  MultiSelect,
  MyoxusSegmentedControl,
  Popover,
  PopoverContent,
  PopoverTarget,
  Select,
  Stack,
  Switch,
} from "@myoxus/ui-facade";
import { useMemo, useState } from "react";

import type { DocumentGraphSelection, DocumentGraphViewModel } from "../model";
import type { GraphColorBy, GraphNodeDisplayMode } from "../visual/graph-flow";
import type { GraphFilterOptions } from "./filter-options";

export type GraphScopeMode = "overview" | "focus";
export type GraphFocusDepth = 1 | 2 | 3;

export function DocumentGraphToolbar({
  canFocus,
  colorBy,
  direction,
  filterOptions,
  filterOptionsLoading,
  focusDepth,
  graph,
  metadataFilter,
  nodeDisplayMode,
  onColorByChange,
  onDirectionChange,
  onFocusDepthChange,
  onMetadataFilterChange,
  onNodeDisplayModeChange,
  onScopeChange,
  onSelect,
  onSelectedTagIdsChange,
  onShowDetails,
  onShowOrphansChange,
  scope,
  selectedTagIds,
  selection,
  showOrphans,
  tagOptions,
}: {
  canFocus: boolean;
  colorBy: GraphColorBy;
  direction: DocumentGraphDirection;
  filterOptions: GraphFilterOptions;
  filterOptionsLoading: boolean;
  focusDepth: GraphFocusDepth;
  graph: DocumentGraphViewModel | null;
  metadataFilter: DocumentGraphMetadataFilterInput | undefined;
  nodeDisplayMode: GraphNodeDisplayMode;
  scope: GraphScopeMode;
  selectedTagIds: string[];
  selection: DocumentGraphSelection | null;
  showOrphans: boolean;
  tagOptions: Array<{ value: string; label: string }>;
  onColorByChange: (colorBy: GraphColorBy) => void;
  onDirectionChange: (direction: DocumentGraphDirection) => void;
  onFocusDepthChange: (depth: GraphFocusDepth) => void;
  onMetadataFilterChange: (
    filter: DocumentGraphMetadataFilterInput | undefined,
  ) => void;
  onNodeDisplayModeChange: (mode: GraphNodeDisplayMode) => void;
  onScopeChange: (scope: GraphScopeMode) => void;
  onSelect: (selection: DocumentGraphSelection | null) => void;
  onSelectedTagIdsChange: (tagIds: string[]) => void;
  onShowDetails: () => void;
  onShowOrphansChange: (show: boolean) => void;
}) {
  const t = useI18n();
  const [filtersOpened, setFiltersOpened] = useState(false);
  const selectedFilterCount =
    (metadataFilter?.statuses?.length ?? 0) +
    (metadataFilter?.documentTypes?.length ?? 0) +
    (metadataFilter?.classifications?.length ?? 0) +
    selectedTagIds.length +
    (scope === "overview" && showOrphans ? 1 : 0) +
    (colorBy !== "none" ? 1 : 0) +
    (nodeDisplayMode !== "auto" ? 1 : 0);

  const searchData = useMemo(
    () => [
      ...(graph?.nodes.map((node) => ({
        label: node.label,
        value: selectionValue({ kind: "document", id: node.key }),
      })) ?? []),
      ...(graph?.databases.map((database) => ({
        label: database.title,
        value: selectionValue({ kind: "database", id: database.id }),
      })) ?? []),
    ],
    [graph],
  );

  const scopeData = useMemo(
    () => [
      {
        value: "overview",
        label: t["com.myoxus.documentGraph.scope.overview"](),
        testId: "document-graph-scope-overview",
      },
      {
        value: "focus",
        label: t["com.myoxus.documentGraph.scope.focus"](),
        testId: "document-graph-scope-focus",
      },
    ],
    [t],
  );

  const depthData = useMemo(
    () => [
      {
        value: "1",
        label: t["com.myoxus.documentGraph.local.depth-one"](),
        testId: "document-graph-depth-1",
      },
      {
        value: "2",
        label: t["com.myoxus.documentGraph.local.depth-two"](),
        testId: "document-graph-depth-2",
      },
      {
        value: "3",
        label: t["com.myoxus.documentGraph.local.depth-three"](),
        testId: "document-graph-depth-3",
      },
    ],
    [t],
  );

  const colorByOptions = useMemo(
    () => [
      {
        value: "none",
        label: t["com.myoxus.documentGraph.color-by.none"](),
      },
      {
        value: "tag",
        label: t["com.myoxus.common.kind.tag"](),
      },
      {
        value: "status",
        label: t["com.myoxus.documentGraph.filter.status"](),
      },
      {
        value: "type",
        label: t["com.myoxus.documentGraph.filter.document-type"](),
      },
    ],
    [t],
  );

  const displayModeOptions = useMemo(
    () => [
      {
        value: "auto",
        label: t["com.myoxus.documentGraph.display-mode.auto"](),
      },
      {
        value: "dots",
        label: t["com.myoxus.documentGraph.display-mode.dots"](),
      },
      {
        value: "cards",
        label: t["com.myoxus.documentGraph.display-mode.cards"](),
      },
    ],
    [t],
  );

  return (
    <Group
      justify="space-between"
      gap="sm"
      wrap="wrap"
      data-myoxus-ui-role="document-graph-toolbar"
    >
      <Select
        clearable
        searchable
        miw="20.625rem"
        controlMaxWidth="22rem"
        aria-label={t["com.myoxus.database.document_link.picker-placeholder"]()}
        placeholder={t[
          "com.myoxus.database.document_link.picker-placeholder"
        ]()}
        data={searchData}
        value={selection ? selectionValue(selection) : null}
        onChange={(value) => onSelect(value ? parseSelection(value) : null)}
      />

      <Group gap="xs" wrap="wrap">
        <MyoxusSegmentedControl
          layout="inline"
          disabled={scope === "overview" && !canFocus}
          data={scopeData}
          value={scope}
          onChange={(next) => {
            if (next === "overview" || next === "focus") {
              onScopeChange(next);
            }
          }}
          testId="document-graph-scope-control"
        />
        {scope === "focus" ? (
          <MyoxusSegmentedControl
            layout="inline"
            data={depthData}
            value={String(focusDepth)}
            onChange={(next) => {
              if (next === "1" || next === "2" || next === "3") {
                onFocusDepthChange(Number(next) as GraphFocusDepth);
              }
            }}
            testId="document-graph-depth-control"
          />
        ) : null}
      </Group>

      <Group gap="xs" wrap="nowrap">
        <Menu
          items={
            <MenuPanel>
              {[
                DocumentGraphDirection.Both,
                DocumentGraphDirection.Incoming,
                DocumentGraphDirection.Outgoing,
              ].map((value) => (
                <MenuItem
                  key={value}
                  selected={direction === value}
                  onSelect={() => onDirectionChange(value)}
                >
                  {directionLabel(t, value)}
                </MenuItem>
              ))}
            </MenuPanel>
          }
        >
          <Button prefix={<NetworkIcon />} variant="secondary">
            {directionLabel(t, direction)}
          </Button>
        </Menu>
        <Popover
          opened={filtersOpened}
          onChange={setFiltersOpened}
          position="bottom-end"
        >
          <PopoverTarget>
            <Button
              data-testid="document-graph-filters-trigger"
              prefix={<FilterIcon />}
              variant="secondary"
              onClick={() => setFiltersOpened((opened) => !opened)}
            >
              {t["com.myoxus.editCollection.filters"]()}
              {selectedFilterCount ? (
                <Badge tone="neutral">{selectedFilterCount}</Badge>
              ) : null}
            </Button>
          </PopoverTarget>
          <PopoverContent>
            <Stack>
              <Switch
                checked={scope === "overview" && showOrphans}
                disabled={scope === "focus"}
                onChange={onShowOrphansChange}
                data-testid="document-graph-show-orphans-switch"
              >
                {t["com.myoxus.documentGraph.filter.show-orphans"]()}
              </Switch>
              <Select
                data={colorByOptions}
                label={t["com.myoxus.documentGraph.color-by.label"]()}
                value={colorBy}
                onChange={(value) =>
                  onColorByChange((value as GraphColorBy | null) ?? "none")
                }
                data-testid="document-graph-color-by-select"
              />
              <Select
                data={displayModeOptions}
                label={t["com.myoxus.documentGraph.display-mode.label"]()}
                value={nodeDisplayMode}
                onChange={(value) =>
                  onNodeDisplayModeChange(
                    (value as GraphNodeDisplayMode | null) ?? "auto",
                  )
                }
                data-testid="document-graph-display-mode-select"
              />
              <Divider space="xs" />
              {tagOptions.length > 0 ? (
                <MultiSelect
                  clearable
                  searchable
                  data={tagOptions}
                  label={t["Tags"]()}
                  placeholder={t["com.myoxus.documentGraph.filter.any"]()}
                  value={selectedTagIds}
                  onChange={onSelectedTagIdsChange}
                  data-testid="document-graph-tag-filter"
                />
              ) : null}
              <MultiSelect
                clearable
                searchable
                disabled={filterOptionsLoading}
                data={filterOptions.statuses}
                label={t["com.myoxus.documentGraph.filter.status"]()}
                placeholder={t["com.myoxus.documentGraph.filter.any"]()}
                value={metadataFilter?.statuses ?? []}
                onChange={(statuses) =>
                  onMetadataFilterChange(
                    compactMetadataFilter({ ...metadataFilter, statuses }),
                  )
                }
              />
              <MultiSelect
                clearable
                searchable
                disabled={filterOptionsLoading}
                data={filterOptions.documentTypes}
                label={t["com.myoxus.documentGraph.filter.document-type"]()}
                placeholder={t["com.myoxus.documentGraph.filter.any"]()}
                value={metadataFilter?.documentTypes ?? []}
                onChange={(documentTypes) =>
                  onMetadataFilterChange(
                    compactMetadataFilter({
                      ...metadataFilter,
                      documentTypes,
                    }),
                  )
                }
              />
              <MultiSelect
                clearable
                searchable
                disabled={filterOptionsLoading}
                data={filterOptions.classifications}
                label={t["com.myoxus.documentGraph.filter.classification"]()}
                placeholder={t["com.myoxus.documentGraph.filter.any"]()}
                value={metadataFilter?.classifications ?? []}
                onChange={(classifications) =>
                  onMetadataFilterChange(
                    compactMetadataFilter({
                      ...metadataFilter,
                      classifications,
                    }),
                  )
                }
              />
            </Stack>
          </PopoverContent>
        </Popover>
        {selection ? (
          <Button
            data-testid="document-graph-show-details"
            prefix={<RightSidebarIcon />}
            variant="secondary"
            onClick={onShowDetails}
          >
            {t["com.myoxus.documentGraph.title"]()}
          </Button>
        ) : null}
      </Group>
    </Group>
  );
}

function compactMetadataFilter(
  filter: DocumentGraphMetadataFilterInput,
): DocumentGraphMetadataFilterInput | undefined {
  return (filter.statuses?.length ?? 0) +
    (filter.documentTypes?.length ?? 0) +
    (filter.classifications?.length ?? 0) >
    0
    ? filter
    : undefined;
}

function selectionValue(selection: DocumentGraphSelection) {
  return `${selection.kind}:${selection.id}`;
}

function parseSelection(value: string): DocumentGraphSelection {
  const separator = value.indexOf(":");
  return {
    kind: value.slice(0, separator) as DocumentGraphSelection["kind"],
    id: value.slice(separator + 1),
  };
}

function directionLabel(
  t: ReturnType<typeof useI18n>,
  value: DocumentGraphDirection,
) {
  switch (value) {
    case DocumentGraphDirection.Incoming:
      return t["com.myoxus.documentGraph.direction.incoming"]();
    case DocumentGraphDirection.Outgoing:
      return t["com.myoxus.documentGraph.direction.outgoing"]();
    case DocumentGraphDirection.Both:
    default:
      return t["com.myoxus.documentGraph.direction.both"]();
  }
}
