// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { FilterParams } from "@myoxus/core/modules/collection-rules";
import type { DocRecord } from "@myoxus/core/modules/doc";
import { IntegrationTypeIcon } from "@myoxus/core/modules/integration";
import { INTEGRATION_TYPE_NAME_MAP } from "@myoxus/core/modules/integration/constant";
import type { IntegrationType } from "@myoxus/core/modules/integration/type";
import { type I18nString, useI18n } from "@myoxus/i18n";
import {
  CloudWorkspaceIcon,
  DatabaseIcon,
  DateTimeIcon,
  EdgelessIcon,
  FavoriteIcon,
  FileIcon,
  FolderIcon,
  HistoryIcon,
  IntegrationsIcon,
  LongerIcon,
  MemberIcon,
  ReadwiseIcon,
  TagIcon,
  TemplateIcon,
  TitleIcon,
} from "@myoxus/icons/react";
import { useLiveData } from "@myoxus/infra";
import { MenuItem } from "@myoxus/ui-facade";
import type { FC, SVGProps } from "react";

import { REGISTER_FIELD_LABEL_KEYS } from "../../modules/document-metadata/utils";
import {
  PlainTextDocGroupHeader,
  StackProperty,
} from "../explorer/pages-view/explorer-doc-item";
import type { GroupHeaderProps } from "../explorer/pages-view/explorer-model";
import { FilterValueMenu, type FilterValueEditorProps } from "../filter";
import * as WP from "../workspace-property-types";
import * as DM from "./document-metadata";
import { FolderPathDocListProperty } from "./folder-path";
import { PageKindFilterValue } from "./page-kind";

type IconFC = FC<SVGProps<SVGSVGElement>>;
type FilterValueFC = FC<FilterValueEditorProps>;

export type SystemPropertyDescriptor = {
  icon: IconFC;
  name: I18nString;
  allowInOrderBy?: boolean;
  allowInGroupBy?: boolean;
  allPagesOnly?: boolean;
  filterMethod?: Record<string, I18nString>;
  filterValue?: FilterValueFC;
  defaultFilter?: Omit<FilterParams, "type" | "key">;
  showInDocList?: "inline" | "stack";
  docListProperty?: FC<{ doc: DocRecord }>;
  groupHeader?: FC<GroupHeaderProps>;
  groupActions?: FC<{ groupId: string }>;
};

function BooleanFilterValue({
  filter,
  isDraft,
  onChange,
  onDraftCompleted,
}: FilterValueEditorProps) {
  const isTrue = filter.value === "true";
  return (
    <FilterValueMenu
      isDraft={isDraft}
      onDraftCompleted={onDraftCompleted}
      items={
        <>
          <MenuItem
            selected={isTrue}
            onClick={() => onChange?.({ ...filter, value: "true" })}
          >
            True
          </MenuItem>
          <MenuItem
            selected={!isTrue}
            onClick={() => onChange?.({ ...filter, value: "false" })}
          >
            False
          </MenuItem>
        </>
      }
    >
      <span>{isTrue ? "True" : "False"}</span>
    </FilterValueMenu>
  );
}

export const FavoriteFilterValue = BooleanFilterValue;
export const SharedFilterValue = BooleanFilterValue;

export function IntegrationTypeFilterValue({
  filter,
  isDraft,
  onChange,
  onDraftCompleted,
}: FilterValueEditorProps) {
  const t = useI18n();
  const labelKey =
    filter.value && Object.hasOwn(INTEGRATION_TYPE_NAME_MAP, filter.value)
      ? INTEGRATION_TYPE_NAME_MAP[filter.value as IntegrationType]
      : undefined;
  return (
    <FilterValueMenu
      isDraft={isDraft}
      onDraftCompleted={onDraftCompleted}
      items={Object.entries(INTEGRATION_TYPE_NAME_MAP).map(([raw, key]) => {
        const type = raw as IntegrationType;
        return (
          <MenuItem
            key={type}
            prefixIcon={<IntegrationTypeIcon type={type} />}
            selected={filter.value === type}
            onClick={() => onChange?.({ ...filter, value: type })}
          >
            {t.t(key)}
          </MenuItem>
        );
      })}
    >
      <span>{labelKey ? t.t(labelKey) : filter.value}</span>
    </FilterValueMenu>
  );
}

export function IntegrationTypeDocListProperty({ doc }: { doc: DocRecord }) {
  const integrationType = useLiveData(doc.integrationType$);
  if (!integrationType) return null;
  const Icon = integrationType === "readwise" ? ReadwiseIcon : IntegrationsIcon;
  return <StackProperty icon={<Icon />}>{integrationType}</StackProperty>;
}

export function IntegrationTypeGroupHeader({
  docCount,
  groupId,
}: GroupHeaderProps) {
  const t = useI18n();
  const label =
    groupId === "readwise"
      ? t["com.myoxus.integration.readwise.name"]()
      : groupId || "No integrations";
  return (
    <PlainTextDocGroupHeader docCount={docCount} groupId={groupId}>
      {label}
    </PlainTextDocGroupHeader>
  );
}

const EQ_METHODS: Record<string, I18nString> = {
  is: "com.myoxus.editCollection.rules.include.is",
  "is-not": "com.myoxus.editCollection.rules.include.is-not",
};
const EMPTY_METHODS: Record<string, I18nString> = {
  "is-not-empty": "com.myoxus.filter.is not empty",
  "is-empty": "com.myoxus.filter.is empty",
};
const META_OPT = { ...EQ_METHODS, ...EMPTY_METHODS };
const META_DATE: Record<string, I18nString> = {
  before: "com.myoxus.filter.before",
  after: "com.myoxus.filter.after",
  ...EMPTY_METHODS,
};

const groupable = (
  icon: IconFC,
  name: I18nString,
  showInDocList: "inline" | "stack",
  docListProperty: FC<{ doc: DocRecord }>,
  groupHeader: FC<GroupHeaderProps>,
  extra: Partial<SystemPropertyDescriptor>,
): SystemPropertyDescriptor => ({
  icon,
  name,
  showInDocList,
  docListProperty,
  groupHeader,
  allowInGroupBy: true,
  allowInOrderBy: true,
  ...extra,
});

const eq = (
  icon: IconFC,
  name: I18nString,
  doc: FC<{ doc: DocRecord }>,
  hdr: FC<GroupHeaderProps>,
  fv: FilterValueFC,
  val: string,
) =>
  groupable(icon, name, "stack", doc, hdr, {
    filterMethod: EQ_METHODS,
    filterValue: fv,
    defaultFilter: { method: "is", value: val },
  });

const meta = (
  icon: IconFC,
  name: I18nString,
  doc: FC<{ doc: DocRecord }>,
  hdr: FC<GroupHeaderProps>,
  isDate = false,
) =>
  groupable(icon, name, isDate ? "inline" : "stack", doc, hdr, {
    filterMethod: isDate ? META_DATE : META_OPT,
    filterValue: DM.DocumentMetadataFilterValue,
    defaultFilter: { method: "is-not-empty" },
  });

/** Declarative catalog of built-in document/system properties across explorer and filters. */
export const SystemPropertyTypes: Record<string, SystemPropertyDescriptor> = {
  title: {
    icon: TitleIcon,
    name: REGISTER_FIELD_LABEL_KEYS.title,
    allowInOrderBy: true,
    filterMethod: { match: "com.myoxus.filter.contains" },
    filterValue: WP.TextFilterValue,
    defaultFilter: { method: "match", value: "" },
  },
  tags: groupable(
    TagIcon,
    REGISTER_FIELD_LABEL_KEYS.tags,
    "stack",
    WP.TagsDocListProperty,
    WP.TagsGroupHeader,
    {
      groupActions: WP.TagsGroupActions,
      filterValue: WP.TagsFilterValue,
      defaultFilter: { method: "is-not-empty" },
      filterMethod: {
        "include-all": "com.myoxus.filter.contains all",
        "include-any-of": "com.myoxus.filter.contains one of",
        "not-include-all": "com.myoxus.filter.does not contains all",
        "not-include-any-of": "com.myoxus.filter.does not contains one of",
        ...EMPTY_METHODS,
      },
    },
  ),
  folderPath: {
    icon: FolderIcon,
    name: "com.myoxus.m.selector.where-folder",
    showInDocList: "stack",
    docListProperty: FolderPathDocListProperty,
  },
  createdBy: groupable(
    MemberIcon,
    REGISTER_FIELD_LABEL_KEYS.createdBy,
    "inline",
    WP.CreatedByDocListInlineProperty,
    WP.ModifiedByGroupHeader,
    {
      filterMethod: { include: "com.myoxus.filter.contains all" },
      filterValue: WP.CreatedByUpdatedByFilterValue,
      defaultFilter: { method: "include", value: "" },
    },
  ),
  updatedBy: groupable(
    MemberIcon,
    "com.myoxus.page-properties.property.updatedBy",
    "inline",
    WP.UpdatedByDocListInlineProperty,
    WP.ModifiedByGroupHeader,
    {
      filterMethod: { include: "com.myoxus.filter.contains all" },
      filterValue: WP.CreatedByUpdatedByFilterValue,
      defaultFilter: { method: "include", value: "" },
    },
  ),
  updatedAt: groupable(
    DateTimeIcon,
    REGISTER_FIELD_LABEL_KEYS.updatedAt,
    "inline",
    WP.UpdatedAtDocListProperty,
    WP.UpdatedAtGroupHeader,
    {
      filterMethod: { ...WP.DateFilterMethod },
      filterValue: WP.UpdatedAtFilterValue,
      defaultFilter: { method: "this-week" },
    },
  ),
  createdAt: groupable(
    HistoryIcon,
    REGISTER_FIELD_LABEL_KEYS.createdAt,
    "inline",
    WP.CreateAtDocListProperty,
    WP.CreatedAtGroupHeader,
    {
      filterMethod: { ...WP.DateFilterMethod },
      filterValue: WP.CreatedAtFilterValue,
      defaultFilter: { method: "this-week" },
    },
  ),
  favorite: {
    icon: FavoriteIcon,
    name: "Favorited",
    filterMethod: { is: "com.myoxus.filter.is" },
    filterValue: FavoriteFilterValue,
  },
  pageKind: {
    icon: DatabaseIcon,
    name: "com.myoxus.workspace-pages.kind.label",
    filterMethod: { is: "com.myoxus.filter.is" },
    filterValue: PageKindFilterValue,
    defaultFilter: { method: "is", value: "all" },
    allPagesOnly: true,
  },
  shared: {
    icon: CloudWorkspaceIcon,
    name: "Shared",
    filterMethod: { is: "com.myoxus.filter.is" },
    filterValue: SharedFilterValue,
  },
  edgelessTheme: eq(
    EdgelessIcon,
    "com.myoxus.page-properties.property.edgelessTheme",
    WP.EdgelessThemeDocListProperty,
    WP.EdgelessThemeGroupHeader,
    WP.EdgelessThemeFilterValue,
    "system",
  ),
  pageWidth: eq(
    LongerIcon,
    "com.myoxus.page-properties.property.pageWidth",
    WP.PageWidthDocListProperty,
    WP.PageWidthGroupHeader,
    WP.PageWidthFilterValue,
    "fullWidth",
  ),
  status: meta(
    HistoryIcon,
    REGISTER_FIELD_LABEL_KEYS.status,
    DM.DocumentStatusDocListProperty,
    DM.DocumentStatusGroupHeader,
  ),
  responsible: {
    icon: MemberIcon,
    name: REGISTER_FIELD_LABEL_KEYS.responsible,
    showInDocList: "inline",
    docListProperty: DM.DocumentResponsibleDocListProperty,
  },
  documentType: meta(
    FileIcon,
    REGISTER_FIELD_LABEL_KEYS.documentType,
    DM.DocumentTypeDocListProperty,
    DM.DocumentTypeGroupHeader,
  ),
  version: meta(
    HistoryIcon,
    REGISTER_FIELD_LABEL_KEYS.version,
    DM.DocumentVersionDocListProperty,
    DM.DocumentVersionGroupHeader,
  ),
  classification: meta(
    TagIcon,
    REGISTER_FIELD_LABEL_KEYS.classification,
    DM.DocumentClassificationDocListProperty,
    DM.DocumentClassificationGroupHeader,
  ),
  reviewDueAt: meta(
    DateTimeIcon,
    REGISTER_FIELD_LABEL_KEYS.reviewDueAt,
    DM.DocumentReviewDueAtDocListProperty,
    DM.DocumentReviewDueAtGroupHeader,
    true,
  ),
  validUntil: meta(
    DateTimeIcon,
    REGISTER_FIELD_LABEL_KEYS.validUntil,
    DM.DocumentValidUntilDocListProperty,
    DM.DocumentValidUntilGroupHeader,
    true,
  ),
  template: eq(
    TemplateIcon,
    "com.myoxus.page-properties.property.template",
    WP.TemplateDocListProperty,
    WP.TemplateGroupHeader,
    WP.TemplateFilterValue,
    "true",
  ),
  integrationType: eq(
    IntegrationsIcon,
    "com.myoxus.integration.integrations",
    IntegrationTypeDocListProperty,
    IntegrationTypeGroupHeader,
    IntegrationTypeFilterValue,
    "readwise",
  ),
};

export type SystemPropertyType = keyof typeof SystemPropertyTypes;

export function isSupportedSystemPropertyType(type?: string): boolean {
  return Boolean(type && Object.hasOwn(SystemPropertyTypes, type));
}
