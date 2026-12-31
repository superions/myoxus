// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useRegionalFormatters } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { type DocRecord, DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { normalizeSearchHandoffQuery } from "@myoxus/core/modules/find-replace";
import { toDocSearchParams } from "@myoxus/core/modules/navigation";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { HighlightText } from "@myoxus/core/modules/quicksearch";
import { ShareDocsListService } from "@myoxus/core/modules/share-doc";
import { WorkbenchLink } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { WorkspacePropertyService } from "@myoxus/core/modules/workspace-property";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import { useI18n } from "@myoxus/i18n";
import {
  ChevronDownIcon,
  ChevronRightIcon,
  DocsIcon,
  ViewIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import track from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import {
  type ComponentProps,
  type HTMLAttributes,
  type HTMLProps,
  memo,
  type MouseEvent,
  type ReactNode,
  useContext,
  useEffect,
  useMemo,
} from "react";

import { EmptyDocs } from "../../myoxus/empty";
import {
  PagePreview,
  type PagePreviewProps,
} from "../../page-list/preview-surface";
import { SystemPropertyTypes } from "../../system-property-types";
import { WorkspacePropertyTypes } from "../../workspace-property-types";
import { getExplorerPropertyDocListPlacement } from "../docs-view/property-placement";
import { ExplorerWorkspaceSettingsPermissionProvider } from "../docs-view/public-status-action";
import {
  type ExplorerItemComponentProps,
  ExplorerItemsView,
  ExplorerListDensityContext,
  resolveListDensity,
} from "../explorer-items-view";
import { ExplorerSelectionToolbar } from "../selection-toolbar";
import {
  listQuickActions,
  MoreMenuButton,
  MoreMenuContent,
  type QuickAction,
  quickActions,
} from "./explorer-actions";
import {
  DocExplorerContext,
  DocExplorerRowViewContext,
  type DocListItemProps,
  EXPLORER_MORE_MENU_OFFSET,
  type ExplorerListDensity,
  type ExplorerPropertyEntry,
  type ExplorerSearchHitContext,
  generateExplorerPropertyList,
  MixId,
} from "./explorer-model";

function formatSearchHitSnippet(
  searchHit: ExplorerSearchHitContext | undefined,
): string | undefined {
  if (!searchHit) return undefined;
  if (searchHit.contextLabel && searchHit.excerpt) {
    return `${searchHit.contextLabel} · ${searchHit.excerpt}`;
  }
  return searchHit.contextLabel || searchHit.excerpt;
}

function isDatabaseRowSearchHit(
  searchHit: ExplorerSearchHitContext | undefined,
): boolean {
  return Boolean(searchHit?.isDatabaseRow || searchHit?.route);
}

export type DocListDensity = ExplorerListDensity;
type DivAttrs = HTMLAttributes<HTMLDivElement>;
const BASE_ITEM = {
  component: "div",
  fullHeight: true,
  fullWidth: true,
  interactive: true,
  role: "presentation",
} as const;
const toggleItem = (list: readonly string[], item: string) =>
  list.includes(item) ? list.filter((x) => x !== item) : [...list, item];
export const StackProperty = ({
  children,
  icon,
}: {
  children?: ReactNode;
  icon?: ReactNode | null;
}) => {
  const { view } = useContext(DocExplorerRowViewContext);
  const isList = view === "list";
  const title =
    typeof children === "string" || typeof children === "number"
      ? String(children)
      : undefined;
  return (
    <UI.BadgeList
      maxWidth={isList ? "10.5rem" : undefined}
      wrap={isList ? "nowrap" : "wrap"}
    >
      <UI.BadgeListItem shrinkable={isList}>
        <UI.Badge prefix={icon ?? undefined} title={title} truncate={isList}>
          {children}
        </UI.Badge>
      </UI.BadgeListItem>
    </UI.BadgeList>
  );
};

export const DocGroupSelection = ({ groupId }: { groupId: string }) => {
  const t = useI18n();
  const ctx = useContext(DocExplorerContext);
  const searchCtx = useLiveData(ctx.searchContext$);
  const groups = useLiveData(ctx.groups$);
  const items = useMemo(() => {
    const rawItems = groups.find((g) => g.key === groupId)?.items ?? [];
    return rawItems.filter(
      (id) => !isDatabaseRowSearchHit(searchCtx?.hitsByDocId.get(id)),
    );
  }, [groupId, groups, searchCtx]);
  const sel = useLiveData(ctx.selectedDocIds$);
  if (items.length === 0) return null;
  const hits = items.filter((id) => sel.includes(id)).length;
  const all = hits === items.length;
  return (
    <UI.Checkbox
      aria-label={t[
        all
          ? "com.myoxus.common.clear-selection"
          : "com.myoxus.page.group-header.select-all"
      ]()}
      checked={all}
      data-myoxus-ui-role="surface-list-group-action"
      indeterminate={hits > 0 && !all}
      onChange={() => {
        const cur = ctx.selectedDocIds$.value;
        const next = all
          ? cur.filter((id) => !items.includes(id))
          : [...new Set([...cur, ...items])];
        ctx.selectedDocIds$.next(next);
        ctx.selectMode$?.next(next.length > 0);
      }}
      onClick={(ev) => ev.stopPropagation()}
      size="xs"
    />
  );
};

export const PlainTextDocGroupHeader = ({
  actions,
  children,
  className,
  docCount,
  groupId,
  icon,
  status,
  ...rest
}: DivAttrs & {
  actions?: ReactNode;
  docCount: number;
  groupId: string;
  icon?: ReactNode;
  status?: ReactNode;
}) => {
  const t = useI18n();
  const ctx = useContext(DocExplorerContext);
  const grp = useLiveData(ctx.groups$).find((g) => g.key === groupId);
  const sel = useLiveData(ctx.selectedDocIds$);
  const collapsed = useLiveData(ctx.collapsedGroups$).includes(groupId);
  const selecting = useLiveData(ctx.selectMode$);
  const view = useLiveData(ctx.view$);
  const counter = selecting ? (
    <UI.MyoxusText
      component="span"
      data-myoxus-ui-role="surface-list-group-meta"
      tone="secondary"
      typographySlot="nav"
    >
      {grp?.items.filter((id) => sel.includes(id)).length}/{grp?.items.length}
    </UI.MyoxusText>
  ) : null;
  const label = (
    <>
      {icon ? (
        <UI.SurfaceListItemIcon size="sm">{icon}</UI.SurfaceListItemIcon>
      ) : null}
      <UI.MyoxusText component="span" tone="secondary" typographySlot="nav">
        {children ?? groupId}
      </UI.MyoxusText>
      {status}
      <UI.MyoxusText component="span" tone="secondary" typographySlot="nav">
        {`· ${docCount}`}
      </UI.MyoxusText>
    </>
  );
  if (view === "list")
    return (
      <UI.Group
        {...rest}
        className={className}
        data-myoxus-ui-role="surface-list-group-label"
        wrap="nowrap"
      >
        <UI.SurfaceListHeaderTitle data-myoxus-ui-role="surface-list-group-title">
          {label}
        </UI.SurfaceListHeaderTitle>
        {counter}
        {actions ? <UI.SurfaceListSpacer /> : null}
        {actions}
      </UI.Group>
    );
  const Arrow = collapsed ? ChevronRightIcon : ChevronDownIcon;
  return (
    <UI.SurfaceListHeader
      data-collapsed={collapsed}
      data-myoxus-ui-role="surface-list-group-header"
      density="section"
    >
      <UI.IconButton
        aria-expanded={!collapsed}
        aria-label={t[collapsed ? "Expand" : "Collapse"]()}
        icon={
          <Arrow
            aria-hidden="true"
            data-myoxus-ui-role="surface-list-group-disclosure"
          />
        }
        onClick={() =>
          ctx.collapsedGroups$.next(
            toggleItem(ctx.collapsedGroups$.value, groupId),
          )
        }
        size="small"
        withoutHover
      />
      <UI.SurfaceListHeaderTitle {...rest} className={className}>
        {label}
      </UI.SurfaceListHeaderTitle>
      {counter}
      <UI.SurfaceListSpacer />
      {actions}
      <DocGroupSelection groupId={groupId} />
    </UI.SurfaceListHeader>
  );
};

const useGroupDef = () => {
  const gb = useLiveData(useContext(DocExplorerContext).groupBy$);
  const props = useLiveData(
    useService(WorkspacePropertyService).sortedProperties$,
  );
  if (!gb) return null;
  if (gb.type === "system") return SystemPropertyTypes[gb.key] ?? null;
  const p = props.find((x) => x.id === gb.key);
  return p ? (WorkspacePropertyTypes[p.type] ?? null) : null;
};

export const ExplorerPropertyGroupHeader = memo(
  function ExplorerPropertyGroupHeader(p: {
    collapsed?: boolean;
    groupId: string;
    interactive?: boolean;
    itemCount: number;
  }) {
    const Header = useGroupDef()?.groupHeader;
    return Header ? (
      <Header
        collapsed={Boolean(p.collapsed)}
        docCount={p.itemCount}
        groupId={p.groupId}
        interactive={p.interactive}
      />
    ) : null;
  },
);

export const ExplorerPropertyGroupActions = memo(
  function ExplorerPropertyGroupActions({ groupId }: { groupId: string }) {
    const Actions = useGroupDef()?.groupActions;
    return Actions ? <Actions groupId={groupId} /> : null;
  },
);

function SystemPropertyCell({
  doc,
  type,
}: {
  doc: DocRecord;
  type: keyof typeof SystemPropertyTypes;
}) {
  const Sys = SystemPropertyTypes[type]?.docListProperty;
  return Sys ? <Sys doc={doc} /> : null;
}

const WorkspacePropertyCell = memo(function WorkspacePropertyCell({
  doc,
  property,
}: {
  doc: DocRecord;
  property: NonNullable<ExplorerPropertyEntry["workspaceProperty"]>;
}) {
  const value$ = useMemo(
    () => doc.customProperty$(property.id),
    [doc, property.id],
  );
  const val = useLiveData(value$);
  const Custom = WorkspacePropertyTypes[property.type]?.docListProperty;
  return Custom ? (
    <Custom doc={doc} propertyInfo={property} value={val} />
  ) : null;
});

function PropertyCell({
  doc,
  entry,
}: {
  doc: DocRecord;
  entry: ExplorerPropertyEntry;
}) {
  if (entry.systemProperty?.showInDocList) {
    return <SystemPropertyCell doc={doc} type={entry.systemProperty.type} />;
  }
  const wp = entry.workspaceProperty;
  if (wp && WorkspacePropertyTypes[wp.type]?.showInDocList) {
    return <WorkspacePropertyCell doc={doc} property={wp} />;
  }
  return null;
}

const entryKey = (e: ExplorerPropertyEntry) =>
  e.systemProperty
    ? `system:${e.systemProperty.type}`
    : e.workspaceProperty
      ? `property:${e.workspaceProperty.id}`
      : "";

const INLINE_ORDER = {
  card: ["createdBy", "updatedBy", "createdAt", "updatedAt"],
  list: ["updatedAt", "createdAt"],
};

/**
 * List rows have room for one timestamp. It follows the active ordering or
 * grouping axis so a list sorted by creation never shows edit times.
 */
function listTimestampType(
  keys: readonly string[] | undefined,
  axis: { key: string; type: string } | undefined,
) {
  const shown = (["createdAt", "updatedAt"] as const).filter((type) =>
    keys?.includes(`system:${type}`),
  );
  const preferred =
    axis?.type === "system" && axis.key === "createdAt"
      ? "createdAt"
      : "updatedAt";
  return shown.includes(preferred) ? preferred : shown[0];
}

const DocProperties = memo(function DocProperties({
  density,
  docId,
  view,
}: {
  density?: DocListDensity;
  docId: string;
  view: "card" | "list";
}) {
  const ctx = useContext(DocExplorerContext);
  const keys = useLiveData(ctx?.displayProperties$);
  const orderBy = useLiveData(ctx?.orderBy$);
  const groupBy = useLiveData(ctx?.groupBy$);
  const doc = useLiveData(useService(DocsService).list.doc$(docId));
  const props = useLiveData(
    useService(WorkspacePropertyService).sortedProperties$,
  );
  const { inline, stack } = useMemo(() => {
    const list = generateExplorerPropertyList(props).filter(
      (e) => e.systemProperty?.type !== "tags",
    );
    const rank = (e: ExplorerPropertyEntry) => {
      const i = INLINE_ORDER[view].indexOf(
        e.systemProperty?.type ?? e.workspaceProperty?.type ?? "",
      );
      return i === -1 ? 999 : i;
    };
    return {
      inline: list
        .filter((e) => getExplorerPropertyDocListPlacement(e) === "inline")
        .sort((a, b) => rank(a) - rank(b)),
      stack: list.filter(
        (e) => getExplorerPropertyDocListPlacement(e) === "stack",
      ),
    };
  }, [props, view]);
  const rowView = useMemo(() => ({ density, view }), [density, view]);
  if (!doc) return null;
  const shown = (e: ExplorerPropertyEntry) => {
    if (e.systemProperty && keys?.includes(`system:${e.systemProperty.type}`)) {
      return true;
    }
    if (
      e.workspaceProperty &&
      keys?.includes(`property:${e.workspaceProperty.id}`)
    ) {
      return true;
    }
    return false;
  };
  const stacked = stack
    .filter(shown)
    .map((e) => <PropertyCell doc={doc} entry={e} key={entryKey(e)} />);
  const Tags = keys?.includes("system:tags")
    ? SystemPropertyTypes.tags?.docListProperty
    : null;
  const tagNode = Tags ? <Tags doc={doc} /> : null;
  const timestampType = listTimestampType(
    keys,
    orderBy?.key === "createdAt" || orderBy?.key === "updatedAt"
      ? orderBy
      : groupBy,
  );
  const inlined = inline.filter(shown).map((e) => {
    const key = entryKey(e);
    const sp = e.systemProperty;
    const wp = e.workspaceProperty;
    if (sp && view === "card")
      return <PropertyCell doc={doc} entry={e} key={key} />;
    if (sp && sp.type !== timestampType) return null;
    if (
      !sp &&
      (!wp ||
        !WorkspacePropertyTypes[wp.type] ||
        (view === "list" && density === "compact"))
    )
      return null;
    const inlineProp = sp ? sp.type : view === "list" ? wp?.type : undefined;
    const isTimestamp = sp?.type === "createdAt" || sp?.type === "updatedAt";
    return (
      <UI.SurfaceListMeta
        data-myoxus-list-inline-property={inlineProp}
        key={key}
        layout={isTimestamp ? "inline-timestamp" : "inline"}
      >
        <PropertyCell doc={doc} entry={e} />
      </UI.SurfaceListMeta>
    );
  });
  if (view === "card") {
    const nonTimestampInlined = inline
      .filter(shown)
      .filter(
        (e) =>
          e.systemProperty?.type !== "createdAt" &&
          e.systemProperty?.type !== "updatedAt",
      )
      .map((e) => <PropertyCell doc={doc} entry={e} key={entryKey(e)} />);
    if (nonTimestampInlined.length === 0 && stacked.length === 0 && !tagNode) {
      return null;
    }
    return (
      <DocExplorerRowViewContext.Provider value={rowView}>
        <UI.SurfaceListMeta layout="card">
          {nonTimestampInlined}
          {stacked}
          {tagNode}
        </UI.SurfaceListMeta>
      </DocExplorerRowViewContext.Provider>
    );
  }
  const hasClusterContent = stacked.length > 0 || Boolean(tagNode);
  return (
    <DocExplorerRowViewContext.Provider value={rowView}>
      {density !== "compact" && hasClusterContent ? (
        <UI.SurfaceListMeta
          layout="row-cluster"
          maxWidth={density === "regular" ? "44%" : "34%"}
        >
          {stacked.length > 0 ? (
            <UI.SurfaceListMeta layout="row-group">
              {stacked}
            </UI.SurfaceListMeta>
          ) : null}
          {tagNode ? (
            <UI.SurfaceListMeta layout="row-group">
              {tagNode}
            </UI.SurfaceListMeta>
          ) : null}
        </UI.SurfaceListMeta>
      ) : null}
      {inlined}
    </DocExplorerRowViewContext.Provider>
  );
});

const DocCardTimestamp = memo(function DocCardTimestamp({
  doc,
}: {
  doc: DocRecord;
}) {
  const t = useI18n();
  const keys = useLiveData(useContext(DocExplorerContext)?.displayProperties$);
  const meta = useLiveData(doc.meta$);
  const { formatDate } = useRegionalFormatters();
  const showUpdated = Boolean(keys?.includes("system:updatedAt"));
  const showCreated = Boolean(keys?.includes("system:createdAt"));
  if (!meta || (!showUpdated && !showCreated)) return null;
  if (showUpdated) {
    const ts = meta.updatedDate ?? meta.createDate;
    if (!ts) return null;
    return (
      <UI.MyoxusText tone="secondary" truncate typographySlot="body-small">
        {t["com.myoxus.workspace-pages.meta.updated"]({
          date: formatDate(ts),
        })}
      </UI.MyoxusText>
    );
  }
  if (!meta.createDate) return null;
  return (
    <UI.MyoxusText tone="secondary" truncate typographySlot="body-small">
      {t["com.myoxus.workspace-pages.meta.created"]({
        date: formatDate(meta.createDate),
      })}
    </UI.MyoxusText>
  );
});

const RawDocIcon = memo(function RawDocIcon({
  id,
  ...p
}: HTMLProps<SVGSVGElement>) {
  const meta = useService(DocDisplayMetaService);
  const Icon = useLiveData(id ? meta.icon$(id) : null);
  return Icon ? <Icon {...p} /> : null;
});
const RawDocTitle = memo(function RawDocTitle({ id }: { id: string }) {
  const t = useI18n();
  const displayTitle = useLiveData(
    useService(DocDisplayMetaService).title$(id),
  );
  const searchCtx = useLiveData(useContext(DocExplorerContext).searchContext$);
  const resolvedTitle =
    (typeof displayTitle === "string" ? displayTitle : "") ||
    searchCtx?.hitsByDocId.get(id)?.title ||
    t["Untitled"]();
  if (searchCtx?.query) {
    return (
      <HighlightText
        text={resolvedTitle}
        highlight={searchCtx.query}
        truncate={false}
      />
    );
  }
  return displayTitle;
});

const DocDragHandle = memo(function DocDragHandle(p: {
  id?: string;
  placement?: "outside-left-center" | "outside-left-top";
}) {
  const ctx = useContext(DocExplorerContext);
  const sel = useLiveData(ctx.selectMode$);
  const show = useLiveData(ctx.showDragHandle$);
  return sel || !p.id || !show ? null : (
    <UI.SurfaceListDragHandle placement={p.placement}>
      <UI.DragHandle />
    </UI.SurfaceListDragHandle>
  );
});

const DocSelectionCheckbox = memo(function DocSelectionCheckbox(p: {
  groupId: string;
  id?: string;
  selectionKey?: string;
  visible?: boolean;
}) {
  const t = useI18n();
  const ctx = useContext(DocExplorerContext);
  const selectMode = useLiveData(ctx.selectMode$);
  const sel$ = p.selectionKey ? ctx.selectedItemKeys$ : ctx.selectedDocIds$;
  const key = p.selectionKey ?? p.id ?? "";
  const isSelected$ = useMemo(
    () => sel$.selector((list) => list.includes(key)),
    [key, sel$],
  );
  const isSelected = useLiveData(isSelected$);
  if (!p.id || !key) return null;
  return (
    <UI.SurfaceListSelectionSlot
      active={Boolean(p.visible || selectMode)}
      data-testid="doc-list-item-select"
    >
      <UI.Checkbox
        aria-label={t["com.myoxus.all-docs.quick-action.select"]()}
        checked={isSelected}
        onChange={() => {
          const next = toggleItem(sel$.value, key);
          sel$.next(next);
          ctx.selectMode$?.next(next.length > 0);
          ctx.prevCheckAnchorId$?.next(
            next.length > 0 ? MixId.create(p.groupId, key) : null,
          );
        }}
        onClick={(e) => e.stopPropagation()}
        size="xs"
      />
    </UI.SurfaceListSelectionSlot>
  );
});

const DocIcon = memo(function DocIcon({
  id,
  ...p
}: ComponentProps<typeof UI.SurfaceListItemIcon>) {
  return useLiveData(useContext(DocExplorerContext).showDocIcon$) ? (
    <UI.SurfaceListItemIcon {...p}>
      <RawDocIcon id={id} />
    </UI.SurfaceListItemIcon>
  ) : null;
});

const DocTitle = memo(function DocTitle({
  id,
  kind = "title",
  ...p
}: ComponentProps<typeof UI.SurfaceListText> & { id: string }) {
  return id ? (
    <UI.SurfaceListText kind={kind} {...p}>
      <RawDocTitle id={id} />
    </UI.SurfaceListText>
  ) : null;
});

type DocPreviewProps = Pick<
  PagePreviewProps,
  | "edgelessFallback"
  | "emptyFallback"
  | "enableLocalTextFallback"
  | "inventoryPreview"
> & { id?: string; kind?: "description" | "preview" };

const RawDocPreview = memo(function RawDocPreview({
  edgelessFallback,
  emptyFallback,
  enableLocalTextFallback,
  id,
  inventoryPreview,
  isCloud,
  kind,
}: DocPreviewProps & {
  id: string;
  isCloud: boolean;
  kind: "description" | "preview";
}) {
  const opts: PagePreviewProps = {
    edgelessFallback,
    emptyFallback,
    enableLocalTextFallback,
    pageId: id,
  };
  if (kind === "preview" && isCloud)
    return (
      <PagePreview
        {...opts}
        fill
        inventoryPreview={inventoryPreview}
        variant="image"
      />
    );
  // Reserve a single line height while cloud list snippets are still loading
  // so Virtuoso starts near its two-line estimate instead of over-mounting ~50%
  // extra compact rows and re-measuring when snippets arrive; `emptyFallback`
  // remains unset so settled preview-less rows still collapse cleanly.
  const loadingPlaceholder =
    isCloud && kind === "description" ? (
      <span aria-hidden="true" data-myoxus-preview-loading="true">
        {"\u00a0"}
      </span>
    ) : undefined;
  return (
    <UI.SurfaceListText
      kind={kind}
      lineClamp={kind === "preview" ? 6 : undefined}
      truncate={kind === "preview" ? false : undefined}
    >
      <PagePreview
        {...opts}
        fallback={loadingPlaceholder}
        visibleListSnippet={isCloud && kind === "description"}
      />
    </UI.SurfaceListText>
  );
});

const DocPreview = memo(function DocPreview(p: DocPreviewProps) {
  const kind = p.kind ?? "description";
  const ctx = useContext(DocExplorerContext);
  const show = useLiveData(ctx.showDocPreview$);
  const searchCtx = useLiveData(ctx.searchContext$);
  const isCloud = useService(WorkspaceService).workspace.flavour !== "local";
  if (!p.id || !show) return null;
  const searchHit = searchCtx?.query
    ? searchCtx.hitsByDocId.get(p.id)
    : undefined;
  const searchExcerpt = formatSearchHitSnippet(searchHit);
  if (searchCtx?.query && searchExcerpt) {
    return (
      <UI.SurfaceListText
        kind={kind}
        lineClamp={kind === "preview" ? 6 : undefined}
        truncate={kind === "preview" ? false : undefined}
      >
        <HighlightText
          text={searchExcerpt}
          highlight={searchCtx.query}
          truncate={false}
        />
      </UI.SurfaceListText>
    );
  }
  return (
    <RawDocPreview
      edgelessFallback={p.edgelessFallback}
      emptyFallback={p.emptyFallback}
      enableLocalTextFallback={p.enableLocalTextFallback}
      id={p.id}
      inventoryPreview={p.inventoryPreview}
      isCloud={isCloud}
      kind={kind}
    />
  );
});

const QuickActionBar = memo(function QuickActionBar({
  actions,
  doc,
  size,
}: {
  actions: QuickAction[];
  doc: DocRecord;
  size?: "small";
}) {
  const t = useI18n();
  const prefs = useLiveData(useContext(DocExplorerContext).displayPreference$);
  return (
    <>
      {actions
        .filter((entry) => Boolean(prefs?.[entry.key]))
        .map(({ Component, key, name, selfManagedTooltip }) =>
          selfManagedTooltip ? (
            <Component key={key} doc={doc} size={size} />
          ) : (
            <UI.Tooltip key={key} content={t.t(name)}>
              <Component aria-label={t.t(name)} doc={doc} size={size} />
            </UI.Tooltip>
          ),
        )}
    </>
  );
});

function DocRowMenuShell({
  children,
  disableContextMenu,
  docId,
  ...itemProps
}: ComponentProps<typeof UI.SurfaceListItem> & {
  disableContextMenu?: boolean;
  docId: string;
}) {
  const allowMore = useLiveData(
    useContext(DocExplorerContext).showMoreOperation$,
  );
  return (
    <UI.ContextMenu
      asChild
      disabled={disableContextMenu || !allowMore}
      items={<MoreMenuContent docId={docId} />}
    >
      <UI.SurfaceListItem {...BASE_ITEM} {...itemProps}>
        {children}
      </UI.SurfaceListItem>
    </UI.ContextMenu>
  );
}

/**
 * Isolated fallback row for search hits whose document record is not yet
 * loaded. Keeping `useRegionalFormatters` here avoids subscribing every live
 * list row to regional preference and `Intl.DateTimeFormat` hooks.
 */
const SearchHitFallbackListRow = memo(function SearchHitFallbackListRow({
  docId,
}: {
  docId: string;
}) {
  const t = useI18n();
  const { formatDateTime } = useRegionalFormatters();
  const searchCtx = useLiveData(useContext(DocExplorerContext).searchContext$);
  const searchHit = searchCtx?.hitsByDocId.get(docId);
  if (!searchHit) return null;
  const hitTitle = searchHit.title || t["Untitled"]();
  const hitSnippet = formatSearchHitSnippet(searchHit);
  return (
    <UI.SurfaceListItem
      {...BASE_ITEM}
      alignItems="center"
      density="compact"
      layout="row"
    >
      <UI.SurfaceListItemIcon size="md">
        <DocsIcon />
      </UI.SurfaceListItemIcon>
      <UI.SurfaceListItemMain grow>
        <UI.SurfaceListText kind="title">
          <HighlightText
            text={hitTitle}
            highlight={searchCtx?.query}
            truncate={false}
          />
        </UI.SurfaceListText>
        {hitSnippet ? (
          <UI.SurfaceListText kind="description">
            <HighlightText
              text={hitSnippet}
              highlight={searchCtx?.query}
              truncate={false}
            />
          </UI.SurfaceListText>
        ) : null}
      </UI.SurfaceListItemMain>
      <UI.SurfaceListSpacer />
      {searchHit.updatedAt &&
      Number.isFinite(Date.parse(searchHit.updatedAt)) ? (
        <UI.SurfaceListMeta layout="inline">
          <UI.MyoxusText
            component="time"
            dateTime={searchHit.updatedAt}
            tone="secondary"
            typographySlot="body-small"
          >
            {t["com.myoxus.workspace-pages.meta.updated"]({
              date: formatDateTime(searchHit.updatedAt),
            })}
          </UI.MyoxusText>
        </UI.SurfaceListMeta>
      ) : null}
    </UI.SurfaceListItem>
  );
});

const ListViewDocBody = memo(function ListViewDocBody({
  density,
  docId,
  groupId,
  rowRef,
  selectionKey,
}: DocListItemProps & {
  density: DocListDensity;
  rowRef?: (node: HTMLDivElement | null) => void;
}) {
  const doc = useLiveData(useService(DocsService).list.doc$(docId));
  const ctx = useContext(DocExplorerContext);
  const searchHit$ = useMemo(
    () =>
      ctx.searchContext$?.selector((search) =>
        search?.hitsByDocId.get(docId),
      ) ?? null,
    [ctx.searchContext$, docId],
  );
  const searchHit = useLiveData(searchHit$);
  const isDatabaseRowHit = Boolean(
    searchHit?.isDatabaseRow || searchHit?.route,
  );
  const sel$ = selectionKey ? ctx.selectedItemKeys$ : ctx.selectedDocIds$;
  const key = selectionKey ?? docId;
  const isSelected$ = useMemo(
    () => sel$.selector((list) => list.includes(key)),
    [key, sel$],
  );
  const isSelected = useLiveData(isSelected$);
  if (!doc) {
    return <SearchHitFallbackListRow docId={docId} />;
  }
  return (
    <DocRowMenuShell
      alignItems="center"
      data-list-density={density}
      density="compact"
      disableContextMenu={isDatabaseRowHit}
      docId={docId}
      layout="row"
      ref={rowRef}
      selected={!isDatabaseRowHit && isSelected}
    >
      {isDatabaseRowHit ? null : <DocDragHandle id={docId} />}
      {isDatabaseRowHit ? null : (
        <DocSelectionCheckbox
          groupId={groupId}
          id={docId}
          selectionKey={selectionKey}
          visible
        />
      )}
      <DocIcon id={docId} size="md" />
      <UI.SurfaceListItemMain
        compact={density === "compact"}
        grow
        reserveReadableWidth={density !== "compact"}
      >
        <DocTitle
          data-myoxus-ui-role="doc-list-title"
          data-testid="doc-list-item-title"
          id={docId}
        />
        <DocPreview id={docId} />
      </UI.SurfaceListItemMain>
      <DocProperties density={density} docId={docId} view="list" />
      {isDatabaseRowHit ? null : (
        <>
          <QuickActionBar actions={listQuickActions} doc={doc} size="small" />
          <MoreMenuButton
            contentOptions={EXPLORER_MORE_MENU_OFFSET}
            docId={docId}
            iconProps={{ size: "small" }}
          />
        </>
      )}
    </DocRowMenuShell>
  );
});

/** Fallback wrapper for standalone `<ListViewDoc>` callers outside `ExplorerItemsView`. */
const StandaloneMeasuredListViewDoc = memo(
  function StandaloneMeasuredListViewDoc(props: DocListItemProps) {
    const { ref, width } = UI.useResponsiveElementSize<HTMLDivElement>();
    return (
      <ListViewDocBody
        {...props}
        density={resolveListDensity(width)}
        rowRef={ref}
      />
    );
  },
);

export const ListViewDoc = memo(function ListViewDoc(props: DocListItemProps) {
  const sharedDensity = useContext(ExplorerListDensityContext);
  if (sharedDensity !== undefined) {
    return <ListViewDocBody {...props} density={sharedDensity} />;
  }
  return <StandaloneMeasuredListViewDoc {...props} />;
});

export const CardViewDoc = memo(function CardViewDoc({
  docId,
  groupId,
  inventoryPreview,
  onReading,
  selectionKey,
}: DocListItemProps & { onReading?: (el: HTMLElement) => void }) {
  const t = useI18n();
  const ctx = useContext(DocExplorerContext);
  const selecting = useLiveData(ctx.selectMode$);
  const sel$ = selectionKey ? ctx.selectedItemKeys$ : ctx.selectedDocIds$;
  const key = selectionKey ?? docId;
  const isSelected$ = useMemo(
    () => sel$.selector((list) => list.includes(key)),
    [key, sel$],
  );
  const isSelected = useLiveData(isSelected$);
  const docsSvc = useService(DocsService);
  const metaSvc = useService(DocumentMetadataCacheService);
  const doc = useLiveData(docsSvc.list.doc$(docId));
  const isTrashed = Boolean(useLiveData(doc?.trash$));
  const hasConfirmedKindStream = Boolean(doc?.confirmedEditorKind$);
  const confirmedEditorKind = useLiveData(doc?.confirmedEditorKind$ ?? null);
  useLiveData(
    useMemo(() => docsSvc.list.primaryMode$(docId), [docId, docsSvc]),
  );
  const indexState = useLiveData(metaSvc.watchIndexState());
  const row =
    indexState.phase === "ready"
      ? metaSvc.getIndexRowByExternalId(docId)
      : undefined;
  const canRead =
    Boolean(row) &&
    !isTrashed &&
    (confirmedEditorKind === "word_document" ||
      ((!hasConfirmedKindStream || confirmedEditorKind === "standard") &&
        (docsSvc.list.getPrimaryMode(docId) ?? row?.primaryMode ?? "page") ===
          "page"));
  const searchCtx = useLiveData(ctx.searchContext$);
  const searchHit = searchCtx?.hitsByDocId.get(docId);
  const isDatabaseRowHit = Boolean(
    searchHit?.isDatabaseRow || searchHit?.route,
  );
  if (!doc) {
    if (!searchHit) return null;
    const hitTitle = searchHit.title || t["Untitled"]();
    const hitSnippet = formatSearchHitSnippet(searchHit);
    return (
      <UI.SurfaceListItem
        {...BASE_ITEM}
        appearance="card"
        density="card"
        layout="column"
      >
        <UI.SurfaceListCardHeader>
          <UI.SurfaceListItemIcon>
            <DocsIcon />
          </UI.SurfaceListItemIcon>
          <UI.SurfaceListText kind="card-title">
            <HighlightText
              text={hitTitle}
              highlight={searchCtx?.query}
              truncate={false}
            />
          </UI.SurfaceListText>
        </UI.SurfaceListCardHeader>
        {hitSnippet ? (
          <UI.SurfaceListText kind="preview" lineClamp={6} truncate={false}>
            <HighlightText
              text={hitSnippet}
              highlight={searchCtx?.query}
              truncate={false}
            />
          </UI.SurfaceListText>
        ) : null}
      </UI.SurfaceListItem>
    );
  }

  const previewBlock = (
    <DocPreview
      kind="preview"
      id={docId}
      inventoryPreview={inventoryPreview}
      enableLocalTextFallback
      emptyFallback={t["com.myoxus.selectPage.empty"]()}
      edgelessFallback={t["com.myoxus.edgelessMode"]()}
    />
  );
  const onSelect = (ev: MouseEvent<HTMLButtonElement>) => {
    ev.preventDefault();
    ev.stopPropagation();
    onReading?.(ev.currentTarget);
  };
  const readTip = t["com.myoxus.editor.toolbar.preview"]();
  const actionCluster = isDatabaseRowHit ? null : (
    <>
      {inventoryPreview && canRead && !selecting && onReading ? (
        <UI.IconButton
          aria-label={readTip}
          data-myoxus-ui-role="document-reading-action"
          icon={<ViewIcon />}
          onClick={onSelect}
          onPointerDown={(ev) => ev.stopPropagation()}
          tooltip={readTip}
        />
      ) : null}
      <QuickActionBar actions={quickActions} doc={doc} />
      {selecting ? (
        <DocSelectionCheckbox
          groupId={groupId}
          id={docId}
          selectionKey={selectionKey}
        />
      ) : (
        <MoreMenuButton
          contentOptions={EXPLORER_MORE_MENU_OFFSET}
          docId={docId}
        />
      )}
    </>
  );
  const titleNode = (
    <DocTitle
      data-myoxus-ui-role="doc-card-title"
      data-testid="doc-list-item-title"
      id={docId}
      kind="card-title"
      lineClamp={inventoryPreview ? 2 : undefined}
      truncate={inventoryPreview ? false : undefined}
    />
  );
  return (
    <DocRowMenuShell
      appearance="card"
      density="card"
      disableContextMenu={isDatabaseRowHit}
      docId={docId}
      layout="column"
      selected={!isDatabaseRowHit && isSelected}
    >
      {isDatabaseRowHit ? null : (
        <DocDragHandle id={docId} placement="outside-left-top" />
      )}
      {inventoryPreview ? (
        <>
          {previewBlock}
          <UI.SurfaceListCardHeader>{titleNode}</UI.SurfaceListCardHeader>
          <DocProperties docId={docId} view="card" />
          <UI.Group
            align="center"
            justify="space-between"
            mt="auto"
            wrap="nowrap"
          >
            <UI.Group align="center" gap="xs" miw={0} wrap="nowrap">
              <DocIcon id={docId} />
              <DocCardTimestamp doc={doc} />
            </UI.Group>
            <UI.Group gap="xs" wrap="nowrap">
              {actionCluster}
            </UI.Group>
          </UI.Group>
        </>
      ) : (
        <>
          <UI.SurfaceListCardHeader>
            <DocIcon id={docId} />
            {titleNode}
            {actionCluster}
          </UI.SurfaceListCardHeader>
          {previewBlock}
          <DocProperties docId={docId} view="card" />
          <UI.Group align="center" gap="xs" mt="auto" wrap="nowrap">
            <DocCardTimestamp doc={doc} />
          </UI.Group>
        </>
      )}
    </DocRowMenuShell>
  );
});

export function applySelectionRange(
  groups: ReadonlyArray<{ items: readonly string[]; key: string }>,
  current: readonly string[],
  anchor: string,
  cursor: string,
): string[] {
  const tokens = groups.flatMap((g) =>
    g.items.map((k) => MixId.create(g.key, k)),
  );
  const anchorIdx = tokens.indexOf(anchor);
  const cursorIdx = tokens.indexOf(cursor);
  if (anchorIdx < 0 || cursorIdx < 0) return [...current];
  const lo = Math.min(anchorIdx, cursorIdx);
  const hi = Math.max(anchorIdx, cursorIdx);
  const next = new Set(current);
  const seen = new Set<string>();
  for (let i = lo; i <= hi; i++) {
    if (tokens[i] === anchor) continue;
    const { docId, groupId } = MixId.parse(tokens[i]);
    if (groupId === null || groupId === undefined || !docId || seen.has(docId))
      continue;
    if (next.has(docId)) next.delete(docId);
    else next.add(docId);
    seen.add(docId);
  }
  return [...next];
}

export const DocListItem = memo(function DocListItem(props: DocListItemProps) {
  const peek = useService(PeekViewService).peekView;
  const ctx = useContext(DocExplorerContext);
  const view = useLiveData(ctx.view$) ?? "list";
  const selecting = useLiveData(ctx.selectMode$);
  const sel$ = props.selectionKey ? ctx.selectedItemKeys$ : ctx.selectedDocIds$;
  const key = props.selectionKey ?? props.docId;
  const isSelected$ = useMemo(
    () => sel$.selector((list) => list.includes(key)),
    [key, sel$],
  );
  const isSelected = useLiveData(isSelected$);
  const searchHit$ = useMemo(
    () =>
      ctx.searchContext$?.selector((search) =>
        search?.hitsByDocId.get(props.docId),
      ) ?? null,
    [ctx.searchContext$, props.docId],
  );
  const searchQuery$ = useMemo(
    () => ctx.searchContext$?.selector((search) => search?.query ?? "") ?? null,
    [ctx.searchContext$],
  );
  const searchHit = useLiveData(searchHit$);
  const searchQuery = useLiveData(searchQuery$) ?? "";
  const isDatabaseRowHit = Boolean(
    searchHit?.isDatabaseRow || searchHit?.route,
  );
  const onClick = (ev: MouseEvent<Element>) => {
    if (isDatabaseRowHit) {
      return;
    }
    const cursor = MixId.create(props.groupId, key);
    if (selecting || ev.shiftKey) ev.preventDefault();
    if (selecting) {
      const anchor = ctx.prevCheckAnchorId$?.value;
      const rangeGroups = (props.selectionGroups ?? ctx.groups$.value).map(
        (group) => ({
          ...group,
          items: group.items.filter(
            (id) =>
              !isDatabaseRowSearchHit(
                ctx.searchContext$?.value?.hitsByDocId.get(id),
              ),
          ),
        }),
      );
      sel$.next(
        ev.shiftKey && anchor
          ? applySelectionRange(rangeGroups, sel$.value, anchor, cursor)
          : toggleItem(sel$.value, key),
      );
      return ctx.prevCheckAnchorId$?.next(cursor);
    }
    if (ev.shiftKey) {
      ctx.selectMode$?.next(true);
      sel$.next([key]);
      return ctx.prevCheckAnchorId$?.next(cursor);
    }
    track.allDocs.list.doc.openDoc();
  };
  const openReading = (element: HTMLElement) =>
    void peek
      .open({ docRef: { docId: props.docId }, element, purpose: "reading" })
      .catch(console.error);
  const { CustomDragPreview, dragRef } = UI.useDraggable<MyoxusDNDData>(
    () => ({
      canDrag: !isDatabaseRowHit,
      // Resolve multi-selection lazily on drag start so checking one row never
      // tears down and re-binds Pragmatic DnD across every visible row.
      data: () => {
        const dragIds =
          props.getDragSelectionDocIds?.() ??
          props.dragSelectionDocIds ??
          sel$.value;
        return {
          entity: { id: props.docId, type: "doc" },
          from: { at: "all-docs:list", groupId: props.groupId },
          selection:
            dragIds.includes(props.docId) && dragIds.length > 1
              ? { ids: dragIds, type: "doc" }
              : undefined,
        };
      },
    }),
    [
      isDatabaseRowHit,
      props.docId,
      props.dragSelectionDocIds,
      props.getDragSelectionDocIds,
      props.groupId,
      sel$,
    ],
  );
  const onKeyDown = (ev: React.KeyboardEvent<HTMLAnchorElement>) => {
    const plain =
      ev.key === " " &&
      !ev.altKey &&
      !ev.ctrlKey &&
      !ev.metaKey &&
      !ev.shiftKey;
    if (
      !plain ||
      isDatabaseRowHit ||
      !props.inventoryPreview ||
      selecting ||
      ev.target !== ev.currentTarget ||
      !ev.currentTarget.querySelector(
        '[data-myoxus-ui-role="document-reading-action"]',
      )
    )
      return;
    ev.preventDefault();
    openReading(ev.currentTarget);
  };
  const itemPath = useMemo(() => {
    if (searchHit?.route) {
      return searchHit.route;
    }
    const params = searchHit?.blockId
      ? (toDocSearchParams({ blockIds: [searchHit.blockId] }) ??
        new URLSearchParams())
      : new URLSearchParams();
    if (searchHit && (searchHit.blockId || searchHit.excerpt)) {
      const normalizedFind = normalizeSearchHandoffQuery(searchQuery);
      if (normalizedFind) {
        params.set("find", normalizedFind);
      }
    }
    const query = params.toString();
    return query
      ? `/${encodeURIComponent(props.docId)}?${query}`
      : `/${props.docId}`;
  }, [props.docId, searchHit, searchQuery]);
  return (
    <>
      <UI.SurfaceListItemFrame
        component={WorkbenchLink}
        data-doc-id={props.docId}
        data-item-key={props.selectionKey}
        data-myoxus-ui-role="doc-list-row-link"
        data-selected={!isDatabaseRowHit && isSelected}
        data-testid="doc-list-item"
        draggable={false}
        onClick={onClick}
        onKeyDown={onKeyDown}
        ref={dragRef}
        to={itemPath}
      >
        {view === "list" ? (
          <ListViewDoc {...props} />
        ) : (
          <CardViewDoc
            {...props}
            onReading={isDatabaseRowHit ? undefined : openReading}
          />
        )}
      </UI.SurfaceListItemFrame>
      <CustomDragPreview>
        <UI.SurfaceListItem
          alignItems="center"
          component="div"
          data-myoxus-ui-role="surface-list-drag-preview"
          density="compact"
          fullWidth
          layout="row"
          role="presentation"
        >
          <UI.SurfaceListItemIcon>
            <RawDocIcon id={props.docId} />
          </UI.SurfaceListItemIcon>
          <UI.SurfaceListText kind="title">
            <RawDocTitle id={props.docId} />
          </UI.SurfaceListText>
        </UI.SurfaceListItem>
      </CustomDragPreview>
    </>
  );
});

export const DocListItemComponent = memo(function DocListItemComponent(
  p: ExplorerItemComponentProps,
) {
  return (
    <DocListItem
      docId={p.itemId}
      groupId={p.groupId}
      inventoryPreview={p.inventoryPreview}
    />
  );
});

/** Unified document explorer view on `ExplorerItemsView` + `ExplorerSelectionToolbar`. */
export const DocsExplorer = (
  opts: Pick<
    ComponentProps<typeof ExplorerItemsView>,
    | "className"
    | "ListGroupFrameComponent"
    | "listScrollOwner"
    | "masonryItemWidthMin"
    | "measuredCards"
  > &
    Pick<
      ComponentProps<typeof ExplorerSelectionToolbar>,
      "onDelete" | "onRestore"
    > & {
      disableMultiDelete?: boolean;
      disableMultiSelectToolbar?: boolean;
      empty?: ReactNode;
      excludeTrashedDocs?: boolean;
      preserveEmptyGroups?: boolean;
    },
) => {
  const excludeTrashed = opts.excludeTrashedDocs ?? true;
  const ctx = useContext(DocExplorerContext);
  const docsService = useService(DocsService);
  const shareService = useService(ShareDocsListService);
  const groupBy = useLiveData(ctx.groupBy$);
  const allGroups = useLiveData(ctx.groups$);
  const searchCtx = useLiveData(ctx.searchContext$);
  const liveIds = useLiveData(docsService.list.nonTrashDocsIds$);
  const trashDocs = useLiveData(docsService.list.trashDocs$ ?? null);
  const view = useLiveData(ctx.view$) ?? "list";
  const previewSize = useLiveData(ctx.previewSize$);
  const collapsed = useLiveData(ctx.collapsedGroups$);
  const visible = useMemo(() => {
    if (!excludeTrashed) return allGroups;
    const allowed = new Set(liveIds);
    const trashed = new Set((trashDocs ?? []).map((doc) => doc.id));
    return allGroups
      .map((g) => ({
        ...g,
        items: g.items.filter(
          (id) =>
            allowed.has(id) ||
            (Boolean(searchCtx?.hitsByDocId.has(id)) && !trashed.has(id)),
        ),
      }))
      .filter((g) => Boolean(opts.preserveEmptyGroups) || g.items.length > 0);
  }, [
    allGroups,
    excludeTrashed,
    liveIds,
    opts.preserveEmptyGroups,
    searchCtx,
    trashDocs,
  ]);
  useEffect(() => shareService.shareDocs?.revalidate(), [shareService]);
  return (
    <ExplorerWorkspaceSettingsPermissionProvider>
      <ExplorerItemsView
        GroupActionsComponent={ExplorerPropertyGroupActions}
        GroupHeaderComponent={ExplorerPropertyGroupHeader}
        GroupSelectionComponent={DocGroupSelection}
        ItemComponent={DocListItemComponent}
        ListGroupFrameComponent={opts.ListGroupFrameComponent}
        className={opts.className}
        collapsedGroups={collapsed}
        empty={
          opts.empty ?? (
            <EmptyDocs
              allowCreate={false}
              data-myoxus-ui-role="docs-empty-state"
            />
          )
        }
        groupBy={Boolean(groupBy)}
        groups={visible}
        listScrollOwner={opts.listScrollOwner}
        masonryItemWidthMin={opts.masonryItemWidthMin}
        measuredCards={Boolean(opts.measuredCards)}
        onCollapsedGroupsChange={(next) => ctx.collapsedGroups$.next(next)}
        previewSize={previewSize}
        view={view}
      />
      <ExplorerSelectionToolbar
        disableDelete={opts.disableMultiDelete}
        disableToolbar={opts.disableMultiSelectToolbar}
        onDelete={opts.onDelete}
        onRestore={opts.onRestore}
      />
    </ExplorerWorkspaceSettingsPermissionProvider>
  );
};
