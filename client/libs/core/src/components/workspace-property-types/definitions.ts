// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { FilterParams } from "@myoxus/core/modules/collection-rules";
import type {
  WorkspacePropertyFilter,
  WorkspacePropertyType as PT,
} from "@myoxus/core/modules/workspace-property";
import type { I18nString, useI18n } from "@myoxus/i18n";
import * as I from "@myoxus/icons/react";
import type { FC, SVGProps } from "react";

import type {
  DocListPropertyProps,
  GroupHeaderProps,
} from "../explorer/pages-view/explorer-model";
import type { PropertyValueProps } from "../properties";

type IconFC = FC<SVGProps<SVGSVGElement>>;
type Opt = readonly [string, I18nString, string?];
export type PropertyFilterControlProps = {
  filter: FilterParams;
  isDraft?: boolean;
  onDraftCompleted?: () => void;
  onChange?: (filter: FilterParams) => void;
};
export type WorkspacePropertyTypeDescriptor<T extends PT = PT> = {
  icon: IconFC;
  value?: FC<PropertyValueProps>;
  allowInOrderBy?: boolean;
  allowInGroupBy?: boolean;
  filterMethod?: { [K in WorkspacePropertyFilter<T>]: I18nString };
  filterValue?: FC<PropertyFilterControlProps>;
  defaultFilter?: Omit<FilterParams, "type" | "key">;
  uniqueId?: string;
  name: I18nString;
  renameable?: boolean;
  description?: I18nString;
  showInDocList?: "inline" | "stack";
  docListProperty?: FC<DocListPropertyProps>;
  groupHeader?: FC<GroupHeaderProps>;
  groupActions?: FC<{ groupId: string }>;
  filterKind?: string;
  options?: readonly Opt[];
};

const F = "com.myoxus.filter";
const R = "com.myoxus.editCollection.rules.include";
const W = "com.myoxus.settings.editorSettings.page.default-page-width";
const T = "com.myoxus.themeSettings";
const mf = (s: string) =>
  Object.fromEntries(
    s.split(" ").map((k) => [k, `${F}.${k.replaceAll("-", " ")}`]),
  );
export const DateFilterMethod = mf(
  "after before between last-3-days last-7-days last-15-days last-30-days this-week this-month this-quarter this-year",
) as Record<string, I18nString>;
const EQ = { is: `${R}.is`, "is-not": `${R}.is-not` } as const;
const EM = mf("is-not-empty is-empty");
const TFM = {
  "include-all": `${F}.contains all`,
  "include-any-of": `${F}.contains one of`,
  "not-include-all": `${F}.does not contains all`,
  "not-include-any-of": `${F}.does not contains one of`,
  ...EM,
};
const NFM = {
  ...Object.fromEntries("< = ≠ ≥ ≤ >".split(" ").map((s) => [s, s])),
  ...EM,
};
const NE = { method: "is-not-empty" };
const PRESETS = {
  tags: ["tags", "inline", TFM, NE],
  text: ["text", "stack", { ...EQ, ...EM }, NE],
  num: ["number", "stack", NFM, NE],
  bool: ["boolean", "stack", EQ, { method: "is", value: "true" }],
  date: ["date", "stack", { ...EM, ...DateFilterMethod }, NE],
  auth: [
    "member",
    "inline",
    { include: `${F}.contains all` },
    { method: "include", value: "" },
  ],
  mdate: ["date", "inline", DateFilterMethod, { method: "this-week" }],
  opt: ["options", "stack", EQ, { method: "is", value: "page" }],
} as const;
const OPTS: Record<string, readonly Opt[]> = {
  docPrimaryMode: [
    ["page", "Page"],
    ["edgeless", "Edgeless"],
    ["presentation", "com.myoxus.sidebar.frame.presentation"],
  ],
  edgelessTheme: [
    ["system", `${T}.auto`],
    ["light", `${T}.light`],
    ["dark", `${T}.dark`],
  ],
  pageWidth: [
    ["standard", `${W}.standard`, "standard-width-trigger"],
    ["fullWidth", `${W}.full-width`, "full-width-trigger"],
  ],
};
const BOOL_G: Record<string, readonly [string, string, boolean?]> = {
  checkbox: ["is-checked", "is-not-checked"],
  journal: ["is-journal", "is-not-journal"],
  template: ["is-template", "is-not-template", true],
};

/** Resolves localized group header labels for mapped workspace property types. */
export function formatGroupLabel(
  type: PT,
  id: string,
  t: ReturnType<typeof useI18n>,
): string {
  if (type === "text") return id || "No Text";
  if (type === "date") return id || "No Date";
  if (type === "number") return id || t[`${F}.empty`]();
  const bg = BOOL_G[type];
  if (bg) {
    if (bg[2] && id !== "true" && id !== "false") return "Default";
    return t.t(
      `com.myoxus.all-docs.group.${id === "true" ? bg[0] : bg[1]}` as I18nString,
    );
  }
  if (type === "docPrimaryMode") {
    if (id === "presentation") return t["com.myoxus.presentationMode"]();
    if (id === "edgeless") return t["com.myoxus.edgelessMode"]();
    return id === "page" ? t["com.myoxus.pageMode"]() : "Default";
  }
  const opt = OPTS[type]?.find((o) => o[0] === id);
  return opt ? t.t(opt[1]) : OPTS[type] ? "Default" : id;
}

const sp = (id: PT, icon: IconFC, p: keyof typeof PRESETS, dv?: string) => {
  const [filterKind, showInDocList, filterMethod, def] = PRESETS[p];
  const name = `com.myoxus.page-properties.property.${id}` as I18nString;
  const renameable = "tags updatedAt createdAt".includes(id)
    ? false
    : id === "template"
      ? true
      : undefined;
  return {
    icon,
    name,
    description: `${name}.tooltips`,
    allowInGroupBy: true,
    allowInOrderBy: true,
    showInDocList,
    filterKind,
    filterMethod,
    defaultFilter: dv ? { method: "is", value: dv } : def,
    options: OPTS[id],
    uniqueId: "text number checkbox date".includes(id) ? undefined : id,
    renameable,
  };
};

/** Declarative schema table for every workspace property type. */
export const PROPERTY_SPECS = {
  tags: sp("tags", I.TagIcon, "tags"),
  text: sp("text", I.TextIcon, "text"),
  number: sp("number", I.NumberIcon, "num"),
  checkbox: sp("checkbox", I.CheckBoxCheckLinearIcon, "bool"),
  date: sp("date", I.DateTimeIcon, "date"),
  createdBy: sp("createdBy", I.MemberIcon, "auth"),
  updatedBy: sp("updatedBy", I.MemberIcon, "auth"),
  updatedAt: sp("updatedAt", I.DateTimeIcon, "mdate"),
  createdAt: sp("createdAt", I.HistoryIcon, "mdate"),
  docPrimaryMode: sp("docPrimaryMode", I.FileIcon, "opt", "page"),
  journal: sp("journal", I.TodayIcon, "bool"),
  edgelessTheme: sp("edgelessTheme", I.EdgelessIcon, "opt", "system"),
  pageWidth: sp("pageWidth", I.LongerIcon, "opt", "fullWidth"),
  template: sp("template", I.TemplateIcon, "bool"),
  unknown: {
    icon: I.PropertyIcon,
    filterKind: "none",
    name: "Unknown",
    renameable: false,
  },
} as unknown as { [K in PT]: WorkspacePropertyTypeDescriptor<K> };
