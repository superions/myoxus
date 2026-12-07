// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { GlobalState } from "@myoxus/core/modules/storage";
import {
  TagService,
  workspaceTagColorRoleOrGrey,
} from "@myoxus/core/modules/tag";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { SplitViewIcon } from "@myoxus/icons/react";
import { useFramework, useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Box,
  MenuItem,
  SearchInput,
  SidebarNavSection,
  SidebarNavSectionBody,
  SidebarNavSectionHeading,
  StructureTreeColorIcon,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useState } from "react";

import type {
  NodeOperation,
  StructureTreeNodeIcon,
} from "../structure-tree/tree-model";
import {
  StructureTreeNode,
  StructureTreeRoot,
} from "../structure-tree/tree-row";
import {
  buildHierarchicalTagTree,
  filterHierarchicalTagTree,
  type FlatTagInput,
  type HierarchicalTagNode,
} from "./tag-tree";

const TAG_EXPLORER_EXPANDED_KEY = "sidebar:section:tag-explorer:expanded";
const FILTER_THRESHOLD = 8;

function TagTreeBranch({
  activeTagId,
  forceExpanded,
  node,
}: {
  activeTagId: string | null;
  forceExpanded: boolean;
  node: HierarchicalTagNode;
}) {
  const t = useI18n();
  const workbenchService = useServiceOptional(WorkbenchService);
  const [collapsed, setCollapsed] = useState(false);

  const TagColorIcon = useMemo<StructureTreeNodeIcon>(
    () =>
      function TagExplorerColorIcon() {
        return <StructureTreeColorIcon color={node.color} />;
      },
    [node.color],
  );

  const operations = useMemo<NodeOperation[]>(() => {
    if (!node.tagId || !workbenchService) return [];
    const targetTagId = node.tagId;
    return [
      {
        index: 0,
        view: (
          <MenuItem
            prefixIcon={<SplitViewIcon />}
            onSelect={() =>
              workbenchService.workbench.openTag(targetTagId, { at: "beside" })
            }
          >
            {t["com.myoxus.workbench.split-view.page-menu-open"]()}
          </MenuItem>
        ),
      },
    ];
  }, [node.tagId, t, workbenchService]);

  const hasChildren = node.children.length > 0;
  const isCollapsed = forceExpanded ? false : collapsed;

  return (
    <StructureTreeNode
      name={node.label}
      icon={TagColorIcon}
      to={node.tagId ? `/tag/${node.tagId}` : undefined}
      active={Boolean(node.tagId && activeTagId === node.tagId)}
      collapsed={!hasChildren || isCollapsed}
      collapsible={hasChildren}
      setCollapsed={setCollapsed}
      onClick={
        !node.tagId && hasChildren
          ? () => setCollapsed((prev) => !prev)
          : undefined
      }
      postfix={
        typeof node.count === "number" ? (
          <Badge tone="neutral">{node.count}</Badge>
        ) : undefined
      }
      operations={operations}
      data-testid={
        node.tagId
          ? `sidebar-tag-explorer-tag-${node.tagId}`
          : `sidebar-tag-explorer-group-${node.path}`
      }
    >
      {node.children.map((child) => (
        <TagTreeBranch
          key={child.path}
          activeTagId={activeTagId}
          forceExpanded={forceExpanded}
          node={child}
        />
      ))}
    </StructureTreeNode>
  );
}

/**
 * Collapsible inline Tag Explorer in the persistent left sidebar.
 * Automatically nests `/`-delimited tags (e.g. `project/alpha`) with live
 * document counts and one-click Split View opening.
 */
export function TagExplorerSidebarSection({
  expanded: controlledExpanded,
  onToggle: controlledToggle,
}: {
  expanded?: boolean;
  onToggle?: () => void;
} = {}) {
  const t = useI18n();
  const framework = useFramework();
  const tagService = useServiceOptional(TagService);
  const workbenchService = useServiceOptional(WorkbenchService);
  const globalState = useMemo(
    () => framework.getOptional(GlobalState) ?? null,
    [framework],
  );
  const isControlled = controlledExpanded !== undefined;

  const [uncontrolledExpanded, setUncontrolledExpanded] = useState(
    () => globalState?.get<boolean>(TAG_EXPLORER_EXPANDED_KEY) ?? true,
  );
  const [filterQuery, setFilterQuery] = useState("");

  useEffect(() => {
    if (isControlled || !globalState) return;
    const subscription = globalState
      .watch<boolean>(TAG_EXPLORER_EXPANDED_KEY)
      .subscribe((value) => {
        setUncontrolledExpanded(value ?? true);
      });
    return () => subscription.unsubscribe();
  }, [globalState, isControlled]);

  const expanded = isControlled ? controlledExpanded : uncontrolledExpanded;
  const toggleExpanded = useCallback(() => {
    if (controlledToggle) {
      controlledToggle();
      return;
    }
    const next = !uncontrolledExpanded;
    setUncontrolledExpanded(next);
    globalState?.set(TAG_EXPLORER_EXPANDED_KEY, next);
  }, [controlledToggle, globalState, uncontrolledExpanded]);

  const catalogWithCounts = useLiveData(
    tagService?.tagList.catalogWithCountsState$,
  );
  const tagMetas = useLiveData(tagService?.tagList.tagMetas$);
  const location = useLiveData(workbenchService?.workbench.location$);

  const activeTagId = useMemo(() => {
    const pathname = location?.pathname ?? "";
    if (!pathname.startsWith("/tag/")) return null;
    return decodeURIComponent(pathname.slice("/tag/".length));
  }, [location?.pathname]);

  const flatTags = useMemo<FlatTagInput[]>(() => {
    const countsById = new Map<string, number>();
    for (const row of catalogWithCounts?.tags ?? []) {
      const total = (row.documentCount ?? 0) + (row.databaseRowCount ?? 0);
      countsById.set(row.id, total);
    }
    const sourceTags = tagMetas ?? [];
    if (sourceTags.length > 0) {
      return sourceTags
        .filter((tag) => !tag.archived)
        .map((tag) => ({
          id: tag.id,
          name: tag.name,
          color: workspaceTagColorRoleOrGrey(tag.color),
          count: countsById.get(tag.id),
        }));
    }
    return (catalogWithCounts?.tags ?? [])
      .filter((tag) => !tag.archived)
      .map((tag) => ({
        id: tag.id,
        name: tag.value,
        color: workspaceTagColorRoleOrGrey(tag.color),
        count: (tag.documentCount ?? 0) + (tag.databaseRowCount ?? 0),
      }));
  }, [catalogWithCounts?.tags, tagMetas]);

  const tree = useMemo(() => buildHierarchicalTagTree(flatTags), [flatTags]);
  const visibleTree = useMemo(
    () => filterHierarchicalTagTree(tree, filterQuery),
    [filterQuery, tree],
  );

  if (flatTags.length === 0) return null;

  const isFiltering = Boolean(filterQuery.trim());

  return (
    <SidebarNavSection
      data-myoxus-ui-role="sidebar-tag-explorer-section"
      data-testid="sidebar-tag-explorer-section"
      scrollable={expanded}
    >
      <SidebarNavSectionHeading expanded={expanded} onToggle={toggleExpanded}>
        {t["com.myoxus.sidebar.tag-explorer.title"]()}
      </SidebarNavSectionHeading>
      {expanded && flatTags.length >= FILTER_THRESHOLD ? (
        <Box flex="0 0 auto" px="xs" pb="xs">
          <SearchInput
            block
            clearable
            value={filterQuery}
            onChange={setFilterQuery}
            placeholder={t[
              "com.myoxus.sidebar.tag-explorer.filter-placeholder"
            ]()}
            aria-label={t[
              "com.myoxus.sidebar.tag-explorer.filter-placeholder"
            ]()}
            data-testid="sidebar-tag-explorer-filter"
          />
        </Box>
      ) : null}
      <SidebarNavSectionBody expanded={expanded} scrollable>
        <StructureTreeRoot density="compact">
          {visibleTree.map((node) => (
            <TagTreeBranch
              key={node.path}
              activeTagId={activeTagId}
              forceExpanded={isFiltering}
              node={node}
            />
          ))}
        </StructureTreeRoot>
      </SidebarNavSectionBody>
    </SidebarNavSection>
  );
}
