// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { OrderByParams } from "@myoxus/core/modules/collection-rules/types";
import { WorkspacePropertyService } from "@myoxus/core/modules/workspace-property";
import { useI18n } from "@myoxus/i18n";
import {
  AllDocsGridViewIcon,
  AllDocsListViewIcon,
  AllDocsMasonryViewIcon,
  NetworkIcon,
  SortDownIcon,
  SortUpIcon,
  ViewIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import track from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import { type ReactNode, type SVGProps, useMemo } from "react";

import { WorkspacePropertyName } from "../../properties";
import {
  isSupportedSystemPropertyType,
  SystemPropertyTypes,
} from "../../system-property-types";
import {
  isSupportedWorkspacePropertyType,
  WorkspacePropertyTypes,
} from "../../workspace-property-types";
import { listQuickActions, quickActions } from "./explorer-actions";
import {
  type AllContentView,
  type DocListItemView,
  type ExplorerDisplayPreference,
  type ExplorerPropertyEntry,
  generateExplorerPropertyList,
} from "./explorer-model";

const VIEW_ICONS = {
  masonry: AllDocsMasonryViewIcon,
  grid: AllDocsGridViewIcon,
  list: AllDocsListViewIcon,
} as const;

export const DocListViewIcon = ({
  view,
  size = "calc(var(--mantine-spacing-lg) + var(--mantine-spacing-xs))",
  ...props
}: {
  size?: number | string;
  view: DocListItemView;
} & SVGProps<SVGSVGElement>) => {
  const Icon = VIEW_ICONS[view];
  return <Icon size={size} {...props} />;
};

/** View switcher for masonry, grid, list, and optional document graph modes. */
export const ViewToggle = ({
  view,
  onViewChange,
  includeGraph = false,
}: {
  view: AllContentView;
  onViewChange: (v: AllContentView) => void;
  includeGraph?: boolean;
}) => {
  const t = useI18n();
  const items: UI.ViewSwitcherItem<AllContentView>[] = [
    ...(["masonry", "grid", "list"] as const).map((v) => ({
      icon: <DocListViewIcon view={v} />,
      label: t[`com.myoxus.all-docs.view.${v}`](),
      value: v,
    })),
    ...(includeGraph
      ? [
          {
            icon: <NetworkIcon />,
            label: t["com.myoxus.documentGraph.title"](),
            value: "graph" as const,
          },
        ]
      : []),
  ];
  return (
    <UI.ViewSwitcher
      aria-label={t.switchView()}
      items={items}
      value={view}
      onChange={(next) => {
        if (next !== "graph")
          track.allDocs.header.viewMode.editDisplayMenu({ type: next });
        onViewChange(next);
      }}
      data-myoxus-ui-role="all-docs-header-view-toggle"
    />
  );
};

function PropertyAxisLabel({ id }: { id: string }) {
  const info = useLiveData(
    useService(WorkspacePropertyService).propertyInfo$(id),
  );
  return info ? <WorkspacePropertyName propertyInfo={info} /> : null;
}
function AxisLabel({ axis }: { axis: { type: string; key: string } }) {
  const t = useI18n();
  if (axis.type === "property") return <PropertyAxisLabel id={axis.key} />;
  const d = isSupportedSystemPropertyType(axis.key)
    ? SystemPropertyTypes[axis.key]
    : null;
  return d ? t.t(d.name) : null;
}
export const OrderByName = ({ orderBy }: { orderBy: OrderByParams }) => (
  <AxisLabel axis={orderBy} />
);

function useEntries(keys?: readonly string[]) {
  const props = useLiveData(
    useService(WorkspacePropertyService).sortedProperties$,
  );
  return useMemo(
    () =>
      generateExplorerPropertyList(props).filter(
        (e) =>
          !keys || (e.systemProperty && keys.includes(e.systemProperty.type)),
      ),
    [props, keys],
  );
}
const eLabel = (e: ExplorerPropertyEntry, t: ReturnType<typeof useI18n>) =>
  e.workspaceProperty ? (
    <WorkspacePropertyName propertyInfo={e.workspaceProperty} />
  ) : e.systemProperty ? (
    t.t(e.systemProperty.name)
  ) : null;

function AxisList({
  mode,
  onSelect,
  systemPropertyKeys,
  value,
}: {
  mode: "groupBy" | "orderBy";
  onSelect?: (next: any) => void;
  systemPropertyKeys?: readonly string[];
  value?: { desc?: boolean; key: string; type: string };
}) {
  const t = useI18n();
  const entries = useEntries(systemPropertyKeys);
  const flag = mode === "groupBy" ? "allowInGroupBy" : "allowInOrderBy";
  return (
    <>
      {entries.map((e) => {
        const sp = e.systemProperty;
        const wp = e.workspaceProperty;
        const ok = sp
          ? Boolean((sp as Record<string, unknown>)[flag])
          : Boolean(
              wp &&
              isSupportedWorkspacePropertyType(wp.type) &&
              WorkspacePropertyTypes[wp.type][flag],
            );
        const key = sp?.type ?? wp?.id;
        if (!ok || !key) return null;
        const type = sp ? "system" : "property";
        const active = value?.type === type && value?.key === key;
        const next =
          mode === "orderBy"
            ? { desc: active ? !value?.desc : false, key, type }
            : { key, type };
        return (
          <UI.MenuItem
            key={`${type}:${key}`}
            onClick={(ev) => {
              ev.preventDefault();
              track.allDocs.header.displayMenu.editDisplayMenu({
                control: mode,
                type: sp?.type ?? "custom-property",
              });
              onSelect?.(next);
            }}
            selected={active}
            suffixIcon={
              mode === "orderBy" && active ? (
                value?.desc ? (
                  <SortDownIcon />
                ) : (
                  <SortUpIcon />
                )
              ) : null
            }
          >
            {eLabel(e, t)}
          </UI.MenuItem>
        );
      })}
      {mode === "groupBy" ? (
        <>
          <UI.Divider size="thinner" space={4} />
          <UI.MenuItem onClick={() => onSelect?.(undefined)}>
            {t["com.myoxus.explorer.display-menu.grouping.remove"]()}
          </UI.MenuItem>
        </>
      ) : null}
    </>
  );
}

export const OrderByList = (p: {
  orderBy?: OrderByParams;
  onChange?: (n: OrderByParams) => void;
  systemPropertyKeys?: readonly string[];
}) => (
  <AxisList
    mode="orderBy"
    value={p.orderBy}
    onSelect={p.onChange}
    systemPropertyKeys={p.systemPropertyKeys}
  />
);

export const DisplayProperties = ({
  displayPreference: pref,
  onDisplayPreferenceChange: onChange,
  requiredSystemProperties = [],
  systemPropertyKeys,
}: {
  displayPreference: ExplorerDisplayPreference;
  onDisplayPreferenceChange: (next: ExplorerDisplayPreference) => void;
  requiredSystemProperties?: readonly string[];
  systemPropertyKeys?: readonly string[];
}) => {
  const t = useI18n();
  const entries = useEntries(systemPropertyKeys);
  const active = pref.displayProperties ?? [];
  const chip = (e: ExplorerPropertyEntry, req = false) => {
    const key = e.systemProperty
      ? `system:${e.systemProperty.type}`
      : e.workspaceProperty
        ? `property:${e.workspaceProperty.id}`
        : null;
    const shown =
      e.systemProperty?.showInDocList ||
      (e.workspaceProperty &&
        WorkspacePropertyTypes[e.workspaceProperty.type]?.showInDocList);
    if (!key || (!shown && !req)) return null;
    return (
      <UI.MenuOptionButton
        key={key}
        active={active.includes(key)}
        disabled={req}
        data-key={key}
        onClick={() => {
          track.allDocs.header.displayMenu.editDisplayMenu({
            control: "displayProperties",
            type: e.systemProperty?.type ?? "custom-property",
          });
          onChange({
            ...pref,
            displayProperties: active.includes(key)
              ? active.filter((k) => k !== key)
              : [...active, key],
          });
        }}
      >
        {eLabel(e, t)}
      </UI.MenuOptionButton>
    );
  };
  return (
    <UI.MenuSection>
      <UI.MenuSectionLabel>
        {t["com.myoxus.all-docs.display.properties"]()}
      </UI.MenuSectionLabel>
      <UI.MenuOptionGroup>
        {entries
          .filter((e) => Boolean(e.systemProperty))
          .map((e) =>
            chip(e, requiredSystemProperties.includes(e.systemProperty!.type)),
          )}
      </UI.MenuOptionGroup>
      <UI.MenuOptionGroup>
        {entries.filter((e) => !e.systemProperty).map((e) => chip(e))}
      </UI.MenuOptionGroup>
      {pref.view === "list" ? (
        <>
          <UI.Divider space={4} size="thinner" />
          <UI.MenuSectionLabel>
            {t["com.myoxus.all-docs.display.list-view"]()}
          </UI.MenuSectionLabel>
          <UI.MenuOptionGroup>
            {(
              [
                ["showDocIcon", "com.myoxus.all-docs.display.list-view.icon"],
                [
                  "showDocPreview",
                  "com.myoxus.all-docs.display.list-view.body",
                ],
              ] as const
            ).map(([k, msg]) => (
              <UI.MenuOptionButton
                key={k}
                active={Boolean(pref[k])}
                onClick={() => onChange({ ...pref, [k]: !pref[k] })}
              >
                {t[msg]()}
              </UI.MenuOptionButton>
            ))}
          </UI.MenuOptionGroup>
        </>
      ) : null}
      {pref.view === "grid" || pref.view === "masonry" ? (
        <>
          <UI.Divider space={4} size="thinner" />
          <UI.MenuSectionLabel>
            {t["com.myoxus.common.preview-size"]()}
          </UI.MenuSectionLabel>
          <UI.MenuOptionGroup>
            {(
              [
                ["compact", "com.myoxus.common.preview-size.compact"],
                ["normal", "com.myoxus.common.preview-size.normal"],
                ["large", "com.myoxus.common.preview-size.large"],
              ] as const
            ).map(([size, msg]) => (
              <UI.MenuOptionButton
                key={size}
                active={(pref.previewSize ?? "normal") === size}
                onClick={() => onChange({ ...pref, previewSize: size })}
              >
                {t[msg]()}
              </UI.MenuOptionButton>
            ))}
          </UI.MenuOptionGroup>
        </>
      ) : null}
    </UI.MenuSection>
  );
};

/** Data-driven display settings popover shared across All content, Collections, and Overview registers. */
export const ExplorerDisplayMenu = ({
  displayPreference: pref,
  leadingItems,
  onDisplayPreferenceChange: onChange,
}: {
  displayPreference: ExplorerDisplayPreference;
  leadingItems?: ReactNode;
  onDisplayPreferenceChange: (n: ExplorerDisplayPreference) => void;
}) => {
  const t = useI18n();
  const quickList = (
    pref.view === "list" ? listQuickActions : quickActions
  ).filter((a) => !a.disabled);
  return (
    <UI.MenuPanel panelWidth="display">
      {leadingItems}
      {leadingItems ? <UI.Divider space={4} size="thinner" /> : null}
      <UI.MenuSub
        items={
          <AxisList
            mode="groupBy"
            value={pref.groupBy}
            onSelect={(groupBy) => onChange({ ...pref, groupBy })}
          />
        }
      >
        <UI.MenuSummaryRow
          label={t["com.myoxus.explorer.display-menu.grouping"]()}
          value={pref.groupBy ? <AxisLabel axis={pref.groupBy} /> : null}
        />
      </UI.MenuSub>
      <UI.MenuSub
        items={
          <OrderByList
            orderBy={pref.orderBy}
            onChange={(orderBy) => onChange({ ...pref, orderBy })}
          />
        }
      >
        <UI.MenuSummaryRow
          label={t["com.myoxus.explorer.display-menu.ordering"]()}
          value={pref.orderBy ? <AxisLabel axis={pref.orderBy} /> : null}
        />
      </UI.MenuSub>
      <UI.Divider space={4} size="thinner" />
      <DisplayProperties
        displayPreference={pref}
        onDisplayPreferenceChange={onChange}
      />
      <UI.Divider space={4} size="thinner" />
      <UI.MenuSub
        items={quickList.map((a) => (
          <UI.MenuItem
            key={a.key}
            prefixIcon={<UI.Checkbox checked={Boolean(pref[a.key])} />}
            onClick={(e) => {
              e.stopPropagation();
              e.preventDefault();
              track.allDocs.header.displayMenu.editDisplayMenu({
                control: "quickActions",
                type: a.key,
              });
              onChange({ ...pref, [a.key]: !pref[a.key] });
            }}
          >
            {t.t(a.name)}
          </UI.MenuItem>
        ))}
      >
        {t["com.myoxus.all-docs.quick-actions"]()}
      </UI.MenuSub>
    </UI.MenuPanel>
  );
};

export const ExplorerDisplayMenuButton = (props: {
  displayPreference: ExplorerDisplayPreference;
  menuProps?: Omit<UI.MenuProps, "children" | "items">;
  onDisplayPreferenceChange: (next: ExplorerDisplayPreference) => void;
}) => {
  const triggerText = useI18n()["com.myoxus.explorer.display-menu.button"]();
  return (
    <UI.Menu
      {...props.menuProps}
      items={
        <ExplorerDisplayMenu
          displayPreference={props.displayPreference}
          onDisplayPreferenceChange={props.onDisplayPreferenceChange}
        />
      }
    >
      <UI.MenuTrigger
        aria-label={triggerText}
        data-myoxus-ui-role="explorer-display-menu-trigger"
        data-testid="explorer-display-menu-button"
        prefix={<ViewIcon />}
      >
        <UI.HeaderActionResponsiveLabel narrow="" wide={triggerText} />
      </UI.MenuTrigger>
    </UI.Menu>
  );
};
