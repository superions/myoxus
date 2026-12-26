import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Box,
  DisclosureCardIndicator,
  DisclosureCardTrigger,
  Divider,
  Masonry,
  type MasonryGroup,
  type MasonryItem,
  Scrollable,
  Stack,
  SurfaceListItem,
  useResponsiveElementSize,
} from "@myoxus/ui-facade";
import {
  type ComponentType,
  createContext,
  forwardRef,
  memo,
  type ReactNode,
  type PropsWithChildren,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Virtuoso } from "react-virtuoso";

import type {
  DocListItemView,
  ExplorerListDensity,
  ExplorerPreviewSize,
} from "./pages-view/explorer-model";

export type { ExplorerListDensity };

/**
 * Container-level list density measured once at the explorer list root so
 * individual list rows do not register per-row `ResizeObserver` instances.
 */
export const ExplorerListDensityContext = createContext<
  ExplorerListDensity | undefined
>(undefined);

/**
 * Shared density tiers for Explorer list rows:
 * - `regular` (`> 900px` or unmeasured `0`): full metadata cluster (`maxWidth: 44%`, max 2 tags + `+N`)
 * - `medium` (`620px < width <= 900px`): compact cluster (`maxWidth: 34%`, max 1 tag + `+N`)
 * - `compact` (`<= 620px`): hides secondary pill cluster so title & actions stay uncluttered
 */
export const resolveListDensity = (width: number): ExplorerListDensity =>
  width > 0 && width <= 620
    ? "compact"
    : width > 0 && width <= 900
      ? "medium"
      : "regular";

export interface ExplorerItemComponentProps {
  groupId: string;
  itemId: string;
  inventoryPreview?: "grid" | "masonry";
}

export interface ExplorerGroupHeaderProps {
  collapsed?: boolean;
  groupId: string;
  interactive?: boolean;
  itemCount: number;
}

export type ExplorerListGroupFrameProps = PropsWithChildren<{
  groupId: string;
  selected?: boolean;
}>;

/**
 * Mantine-backed frame for one grouped list section. Specialized scopes may
 * wrap its behaviour (for example, a semantic drop target) while preserving
 * the shared row density and selected-state chrome.
 */
export const ExplorerListGroupFrame = forwardRef<
  HTMLElement,
  ExplorerListGroupFrameProps
>(function ExplorerListGroupFrame({ children, groupId, selected }, ref) {
  return (
    <SurfaceListItem
      ref={ref}
      alignItems="center"
      density="compact"
      layout="row"
      selected={selected}
      data-group-id={groupId}
      data-myoxus-ui-role="explorer-list-accordion-header"
    >
      {children}
    </SurfaceListItem>
  );
});

const InventoryPreviewLayoutContext = createContext<"grid" | "masonry">("grid");

export type ExplorerListScrollOwner = "explorer" | "parent";

const cardAspectRatios = [1.26, 1.304, 1.13, 1.391, 1.521];
const accordionGroupValue = (groupId: string) => `group:${groupId}`;
// Masonry consumes height/width, while the card presets are width/height.
const masonryHeightRatio = (aspectRatio: number) => 1 / aspectRatio;
const calcCardRatioById = (id: string) => {
  if (!id) return masonryHeightRatio(cardAspectRatios[0]);
  const hash = [...id].reduce(
    (value, character) => (value * 31 + character.charCodeAt(0)) >>> 0,
    0,
  );
  return masonryHeightRatio(cardAspectRatios[hash % cardAspectRatios.length]);
};

type ExplorerVirtualRow =
  | {
      collapsed: boolean;
      groupId: string;
      itemCount: number;
      key: string;
      kind: "group";
      /** Every group after the first is visually separated from its predecessor. */
      separated: boolean;
    }
  | {
      groupId: string;
      itemId: string;
      key: string;
      kind: "item";
    };

function findScrollableParent(node: HTMLElement): HTMLElement {
  let parent = node.parentElement;
  while (parent) {
    const overflowY = getComputedStyle(parent).overflowY;
    if (overflowY === "auto" || overflowY === "scroll") return parent;
    parent = parent.parentElement;
  }
  return document.scrollingElement instanceof HTMLElement
    ? document.scrollingElement
    : document.documentElement;
}

const ExplorerVirtualGroupRow = memo(function ExplorerVirtualGroupRow({
  collapsed,
  GroupActionsComponent,
  GroupHeaderComponent,
  GroupSelectionComponent,
  groupId,
  itemCount,
  ListGroupFrameComponent,
  onToggleGroup,
  separated,
}: {
  collapsed: boolean;
  GroupActionsComponent?: ComponentType<{ groupId: string }>;
  GroupHeaderComponent?: ComponentType<ExplorerGroupHeaderProps>;
  GroupSelectionComponent?: ComponentType<{ groupId: string }>;
  groupId: string;
  itemCount: number;
  ListGroupFrameComponent: ComponentType<ExplorerListGroupFrameProps>;
  onToggleGroup: (groupId: string) => void;
  separated: boolean;
}) {
  // The flat Virtuoso row model has no Mantine `AccordionItem` boundary, so
  // the native item divider that separates explorer groups (for example the
  // day groups of All content) is restored with the Facade `Divider` instead.
  // The flex Stack keeps the divider margins inside the measured row; a block
  // wrapper would let them collapse through Virtuoso's item element and make
  // every separated group row measure shorter than its rendered height.
  return (
    <Stack gap={0}>
      {separated ? <Divider space="md" /> : null}
      <ListGroupFrameComponent groupId={groupId}>
        {GroupSelectionComponent ? (
          <GroupSelectionComponent groupId={groupId} />
        ) : null}
        {itemCount > 0 ? (
          <Box flex="1 1 auto" miw={0}>
            <DisclosureCardTrigger
              aria-expanded={!collapsed}
              data-myoxus-ui-role="explorer-list-accordion-control"
              expanded={!collapsed}
              fullWidth
              onClick={() => onToggleGroup(groupId)}
            >
              <Box flex="1 1 auto" miw={0}>
                {GroupHeaderComponent ? (
                  <GroupHeaderComponent
                    collapsed={collapsed}
                    groupId={groupId}
                    itemCount={itemCount}
                    interactive={false}
                  />
                ) : null}
              </Box>
              <DisclosureCardIndicator expanded={!collapsed} />
            </DisclosureCardTrigger>
          </Box>
        ) : (
          <Box flex="1 1 auto" data-myoxus-ui-role="explorer-list-static-group">
            {GroupHeaderComponent ? (
              <GroupHeaderComponent
                collapsed={collapsed}
                groupId={groupId}
                itemCount={0}
                interactive={false}
              />
            ) : null}
          </Box>
        )}
        {GroupActionsComponent ? (
          <GroupActionsComponent groupId={groupId} />
        ) : null}
      </ListGroupFrameComponent>
    </Stack>
  );
});

/**
 * Virtualize parent-scrolled explorer group headers and rows inside one shared
 * Virtuoso instance without taking ownership of the surrounding workbench
 * viewport. Mounting one Virtuoso instead of one per group avoids O(G)
 * scroll-parent probes, offscreen group DOM, and concurrent Virtuoso engines.
 */
function VirtualizedExplorerRowList({
  GroupActionsComponent,
  GroupHeaderComponent,
  GroupSelectionComponent,
  ItemComponent,
  ListGroupFrameComponent,
  logicalItemCount,
  onToggleGroup,
  rows,
}: {
  GroupActionsComponent?: ComponentType<{ groupId: string }>;
  GroupHeaderComponent?: ComponentType<ExplorerGroupHeaderProps>;
  GroupSelectionComponent?: ComponentType<{ groupId: string }>;
  ItemComponent: ComponentType<ExplorerItemComponentProps>;
  ListGroupFrameComponent: ComponentType<ExplorerListGroupFrameProps>;
  logicalItemCount: number;
  onToggleGroup: (groupId: string) => void;
  rows: readonly ExplorerVirtualRow[];
}) {
  const parentProbeRef = useRef<HTMLDivElement>(null);
  const [scrollParent, setScrollParent] = useState<HTMLElement | null>(null);

  useLayoutEffect(() => {
    const probe = parentProbeRef.current;
    if (probe) setScrollParent(findScrollableParent(probe));
  }, []);

  const computeItemKey = useCallback(
    (_index: number, row: ExplorerVirtualRow) => row.key,
    [],
  );

  const renderRow = useCallback(
    (_index: number, row: ExplorerVirtualRow) => {
      if (row.kind === "group") {
        return (
          <ExplorerVirtualGroupRow
            collapsed={row.collapsed}
            GroupActionsComponent={GroupActionsComponent}
            GroupHeaderComponent={GroupHeaderComponent}
            GroupSelectionComponent={GroupSelectionComponent}
            groupId={row.groupId}
            itemCount={row.itemCount}
            ListGroupFrameComponent={ListGroupFrameComponent}
            onToggleGroup={onToggleGroup}
            separated={row.separated}
          />
        );
      }
      return <ItemComponent itemId={row.itemId} groupId={row.groupId} />;
    },
    [
      GroupActionsComponent,
      GroupHeaderComponent,
      GroupSelectionComponent,
      ItemComponent,
      ListGroupFrameComponent,
      onToggleGroup,
    ],
  );

  if (!scrollParent) {
    return (
      <Box
        ref={parentProbeRef}
        data-myoxus-ui-role="explorer-list-scroll-parent-probe"
      />
    );
  }

  return (
    <Virtuoso
      computeItemKey={computeItemKey}
      customScrollParent={scrollParent}
      data={rows}
      data-logical-item-count={logicalItemCount}
      data-myoxus-ui-role="explorer-list-virtualized"
      // Measured desktop rows with a description are 48px. This is an estimate,
      // not a fixed UI height: Virtuoso still measures variable rows and themes.
      // An estimate skips the single-row probe without mounting offscreen rows.
      defaultItemHeight={48}
      itemContent={renderRow}
    />
  );
}

/**
 * Shared list/grid/masonry shell for document-only and mixed Page explorers.
 * Item capability dispatch remains outside this presentational layer.
 */
export function ExplorerItemsView({
  className,
  collapsedGroups,
  empty,
  GroupActionsComponent,
  GroupHeaderComponent,
  ListGroupFrameComponent = ExplorerListGroupFrame,
  GroupSelectionComponent,
  groups,
  groupBy,
  ItemComponent,
  listScrollOwner = "explorer",
  masonryItemWidthMin,
  measuredCards = false,
  previewSize = "normal",
  onCollapsedGroupsChange,
  view,
}: {
  className?: string;
  collapsedGroups: readonly string[];
  empty: ReactNode;
  GroupActionsComponent?: ComponentType<{ groupId: string }>;
  GroupHeaderComponent?: ComponentType<ExplorerGroupHeaderProps>;
  ListGroupFrameComponent?: ComponentType<ExplorerListGroupFrameProps>;
  GroupSelectionComponent?: ComponentType<{ groupId: string }>;
  groups: readonly { key: string; items: string[] }[];
  groupBy: boolean;
  ItemComponent: ComponentType<ExplorerItemComponentProps>;
  listScrollOwner?: ExplorerListScrollOwner;
  masonryItemWidthMin?: number;
  measuredCards?: boolean;
  previewSize?: ExplorerPreviewSize;
  onCollapsedGroupsChange: (groups: string[]) => void;
  view: DocListItemView;
}) {
  const responsivePaddingX = useCallback(
    (width: number) => (width > 500 ? 24 : width > 393 ? 20 : 16),
    [],
  );
  const InventoryItemComponent = useMemo(
    () =>
      function InventoryItem(props: ExplorerItemComponentProps) {
        const inventoryPreview = useContext(InventoryPreviewLayoutContext);
        return <ItemComponent {...props} inventoryPreview={inventoryPreview} />;
      },
    [ItemComponent],
  );
  const { ref: listContainerRef, width: listContainerWidth } =
    useResponsiveElementSize<HTMLDivElement>();
  const listDensity = resolveListDensity(listContainerWidth);
  const collapsedSet = useMemo(
    () => new Set(collapsedGroups),
    [collapsedGroups],
  );
  const collapsedGroupsRef = useRef(collapsedGroups);
  collapsedGroupsRef.current = collapsedGroups;
  const handleToggleGroup = useCallback(
    (groupId: string) => {
      const current = collapsedGroupsRef.current;
      onCollapsedGroupsChange(
        current.includes(groupId)
          ? current.filter((key) => key !== groupId)
          : [...current, groupId],
      );
    },
    [onCollapsedGroupsChange],
  );
  const { virtualRows, logicalItemCount } = useMemo(() => {
    if (view !== "list" || listScrollOwner !== "parent") {
      return { logicalItemCount: 0, virtualRows: [] as ExplorerVirtualRow[] };
    }
    const rows: ExplorerVirtualRow[] = [];
    let itemTotal = 0;
    for (const group of groups) {
      const collapsed = groupBy && collapsedSet.has(group.key);
      if (groupBy) {
        rows.push({
          collapsed,
          groupId: group.key,
          itemCount: group.items.length,
          key: `group:${group.key}`,
          kind: "group",
          separated: rows.length > 0,
        });
      }
      if (!collapsed) {
        for (const itemId of group.items) {
          rows.push({
            groupId: group.key,
            itemId,
            key: `item:${group.key}:${itemId}`,
            kind: "item",
          });
          itemTotal += 1;
        }
      }
    }
    return { logicalItemCount: itemTotal, virtualRows: rows };
  }, [collapsedSet, groupBy, groups, listScrollOwner, view]);
  const expandedGroupIds = useMemo(
    () =>
      groups
        .filter((group) => !collapsedSet.has(group.key))
        .map((group) => accordionGroupValue(group.key)),
    [collapsedSet, groups],
  );
  const handleAccordionChange = useCallback(
    (nextValue: string | string[] | null) => {
      const expandedIds = Array.isArray(nextValue)
        ? nextValue
        : nextValue
          ? [nextValue]
          : [];
      onCollapsedGroupsChange(
        groups
          .filter(
            (group) => !expandedIds.includes(accordionGroupValue(group.key)),
          )
          .map((group) => group.key),
      );
    },
    [groups, onCollapsedGroupsChange],
  );

  if (groups.length === 0) return empty;

  if (view === "list") {
    if (listScrollOwner === "parent") {
      return (
        <ExplorerListDensityContext.Provider value={listDensity}>
          <Box
            ref={listContainerRef}
            miw={0}
            w="100%"
            data-myoxus-ui-role="explorer-list-parent-owned"
          >
            <VirtualizedExplorerRowList
              GroupActionsComponent={GroupActionsComponent}
              GroupHeaderComponent={GroupHeaderComponent}
              GroupSelectionComponent={GroupSelectionComponent}
              ItemComponent={ItemComponent}
              ListGroupFrameComponent={ListGroupFrameComponent}
              logicalItemCount={logicalItemCount}
              onToggleGroup={handleToggleGroup}
              rows={virtualRows}
            />
          </Box>
        </ExplorerListDensityContext.Provider>
      );
    }

    const listContent = groupBy ? (
      // Unmount collapsed explorer groups immediately (`transitionDuration={0}`
      // avoids Mantine 9's async collapse exit/enter lag while keeping collapsed
      // explorer rows out of React's hidden `<Activity>` retention pool).
      <Accordion
        multiple
        keepMounted={false}
        transitionDuration={0}
        value={expandedGroupIds}
        onChange={handleAccordionChange}
        data-myoxus-ui-role="explorer-list-accordion"
      >
        {groups.map((group) => (
          <AccordionItem
            key={group.key}
            value={accordionGroupValue(group.key)}
            data-myoxus-ui-role="explorer-list-accordion-item"
          >
            <ListGroupFrameComponent groupId={group.key}>
              {GroupSelectionComponent ? (
                <GroupSelectionComponent groupId={group.key} />
              ) : null}
              {group.items.length > 0 ? (
                <AccordionControl
                  flex="1 1 auto"
                  data-myoxus-ui-role="explorer-list-accordion-control"
                >
                  {GroupHeaderComponent ? (
                    <GroupHeaderComponent
                      groupId={group.key}
                      itemCount={group.items.length}
                      interactive={false}
                    />
                  ) : null}
                </AccordionControl>
              ) : (
                <Box
                  flex="1 1 auto"
                  data-myoxus-ui-role="explorer-list-static-group"
                >
                  {GroupHeaderComponent ? (
                    <GroupHeaderComponent
                      groupId={group.key}
                      itemCount={0}
                      interactive={false}
                    />
                  ) : null}
                </Box>
              )}
              {GroupActionsComponent ? (
                <GroupActionsComponent groupId={group.key} />
              ) : null}
            </ListGroupFrameComponent>
            {group.items.length > 0 ? (
              <AccordionPanel
                flushHorizontal
                data-myoxus-ui-role="explorer-list-accordion-panel"
              >
                {group.items.map((itemId) => (
                  <ItemComponent
                    key={`${group.key}:${itemId}`}
                    itemId={itemId}
                    groupId={group.key}
                  />
                ))}
              </AccordionPanel>
            ) : null}
          </AccordionItem>
        ))}
      </Accordion>
    ) : (
      groups.flatMap((group) =>
        group.items.map((itemId) => (
          <ItemComponent
            key={`${group.key}:${itemId}`}
            itemId={itemId}
            groupId={group.key}
          />
        )),
      )
    );

    return (
      <ExplorerListDensityContext.Provider value={listDensity}>
        <Scrollable.Viewport
          className={className}
          fill
          data-myoxus-ui-role="explorer-list-accordion-viewport"
        >
          <Box ref={listContainerRef} miw={0} w="100%">
            {listContent}
          </Box>
        </Scrollable.Viewport>
      </ExplorerListDensityContext.Provider>
    );
  }

  const masonryItems = groups.map(
    (group) =>
      ({
        id: group.key,
        Component: groupBy ? GroupHeaderComponent : undefined,
        height: groupBy ? 24 : 0,
        items: group.items.map(
          (itemId) =>
            ({
              id: itemId,
              Component: measuredCards ? InventoryItemComponent : ItemComponent,
              ...(measuredCards
                ? { measured: true as const }
                : {
                    ratio:
                      view === "grid"
                        ? masonryHeightRatio(cardAspectRatios[0])
                        : calcCardRatioById(itemId),
                  }),
            }) satisfies MasonryItem,
        ),
      }) satisfies MasonryGroup,
  );

  return (
    <InventoryPreviewLayoutContext.Provider
      value={view === "grid" ? "grid" : "masonry"}
    >
      <Masonry
        className={className}
        items={masonryItems}
        layoutMode={measuredCards && view === "grid" ? "grid" : "masonry"}
        scrollOwner={measuredCards ? "parent" : "self"}
        measuredCardSize={measuredCards ? previewSize : undefined}
        gapY={BUILD_CONFIG.isMobileEdition ? 12 : 24}
        gapX={BUILD_CONFIG.isMobileEdition ? 12 : 24}
        groupsGap={12}
        groupHeaderGapWithItems={12}
        itemWidthMin={masonryItemWidthMin ?? 220}
        preloadHeight={100}
        itemWidth="stretch"
        virtualScroll
        collapsedGroups={[...collapsedGroups]}
        paddingY={BUILD_CONFIG.isMobileEdition ? 12 : 0}
        paddingX={BUILD_CONFIG.isMobileEdition ? 16 : responsivePaddingX}
      />
    </InventoryPreviewLayoutContext.Provider>
  );
}
