// SPDX-License-Identifier: AGPL-3.0-or-later

import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { isSupportedSystemPropertyType } from "@myoxus/core/components/system-property-types";
import { OrderByName } from "@myoxus/core/components/explorer/pages-view";
import { metadataIndexDisplayValue } from "@myoxus/core/modules/document-metadata/utils";
import { TagItem } from "@myoxus/core/components/tags";
import type { CanonicalMetadataKey } from "@myoxus/core/modules/document-metadata/types";
import { formatRegionalDateTime } from "@myoxus/core/modules/i18n";
import { isWorkspaceTagColorRole } from "@myoxus/core/modules/tag/color-role";
import { WorkbenchLink } from "@myoxus/core/modules/workbench";
import type { WorkspaceOverviewQuery } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { FileIcon } from "@myoxus/icons/react";
import {
  BadgeList,
  BadgeListItem,
  Group,
  MyoxusText,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
  Text,
} from "@myoxus/ui-facade";
import { useMemo } from "react";
import {
  defaultOverviewRegisterPresentation,
  registerMetadataLookups,
} from "./presentation";

type Page = NonNullable<
  NonNullable<WorkspaceOverviewQuery["workspace"]>["overview"]
>;
type Document = Page["documents"][number];

const NOWRAP_REGISTER_COLUMNS = new Set([
  "status",
  "documentType",
  "classification",
  "version",
  "createdBy",
  "createdAt",
  "updatedAt",
  "reviewDueAt",
  "validFrom",
  "validUntil",
  "documentNumber",
  "language",
  "retentionPolicy",
]);

const TABULAR_REGISTER_COLUMNS = new Set([
  "version",
  "createdAt",
  "updatedAt",
  "reviewDueAt",
  "validFrom",
  "validUntil",
  "documentNumber",
]);

/** Read-only cells over the native admitted page. Sorting, membership, labels
 * and pagination stay with its server owner; cells never hydrate editor models.
 */
export function WorkspaceOverviewRegister({
  page,
  workspaceId,
  displayProperties,
}: {
  page: Pick<Page, "documents"> & Partial<Pick<Page, "registerPresentation">>;
  displayProperties?: string[];
  workspaceId: string;
}) {
  const t = useI18n();
  const regionalPreferences = useRegionalPreferences();
  const { jumpToWorkspaceResource } = useNavigateHelper();
  const columns = (
    displayProperties ??
    (page.registerPresentation ?? defaultOverviewRegisterPresentation)
      .displayProperties
  )
    .map((key) => key.slice("system:".length))
    .filter(isSupportedSystemPropertyType);
  const lookups = useMemo(
    () => registerMetadataLookups(page.documents),
    [page.documents],
  );
  const messages = {
    loading: t["com.myoxus.document-metadata.loading"](),
    notSet: t["com.myoxus.document-metadata.value.not-set"](),
    unversionedChanges:
      t["com.myoxus.document-metadata.value.unversioned-changes"](),
    version: t["Version"](),
    changedSuffix: t["com.myoxus.document-metadata.value.changed"](),
  };
  const time = (value: string | null | undefined) =>
    value ? (
      <MyoxusText
        component="time"
        typographySlot="caption"
        tone="secondary"
        textWrap="nowrap"
        dateTime={value}
      >
        {formatRegionalDateTime(value, regionalPreferences)}
      </MyoxusText>
    ) : (
      "–"
    );
  const value = (document: Document, column: string) => {
    switch (column) {
      case "title":
        return (
          <Group align="flex-start" gap="xs" miw={0} wrap="nowrap">
            <FileIcon
              aria-hidden="true"
              style={{ flexShrink: 0, marginTop: "var(--mantine-spacing-2xs)" }}
            />
            {document.resource.workspaceId === workspaceId ? (
              <Text
                component={WorkbenchLink}
                miw={0}
                to={`/${encodeURIComponent(document.resource.id)}`}
              >
                {document.title || t["Untitled"]()}
              </Text>
            ) : (
              <Text
                component="a"
                miw={0}
                href={`/workspace/${encodeURIComponent(document.resource.workspaceId)}/${encodeURIComponent(document.resource.id)}`}
                onClick={(event) => {
                  if (
                    event.button === 0 &&
                    !event.metaKey &&
                    !event.ctrlKey &&
                    !event.shiftKey &&
                    !event.altKey
                  ) {
                    event.preventDefault();
                    jumpToWorkspaceResource(document.resource);
                  }
                }}
              >
                {document.title || t["Untitled"]()}
              </Text>
            )}
          </Group>
        );
      case "createdBy":
        return document.createdByName || "–";
      case "createdAt":
        return time(document.createdAt);
      case "updatedAt":
        return time(document.updatedAt);
      case "tags":
        return document.tags.length ? (
          <BadgeList>
            {document.tags.map((tag) => {
              if (!isWorkspaceTagColorRole(tag.colorRole))
                throw new Error("Unsupported workspace tag color role");
              return (
                <BadgeListItem key={tag.id}>
                  <TagItem
                    mode="list-tag"
                    tag={{
                      id: tag.id,
                      name: tag.name,
                      color: tag.colorRole,
                      archived: tag.archived,
                    }}
                  />
                </BadgeListItem>
              );
            })}
          </BadgeList>
        ) : (
          "–"
        );
      default:
        return document.metadata
          ? metadataIndexDisplayValue(
              document.metadata,
              column as CanonicalMetadataKey,
              lookups,
              messages,
              regionalPreferences,
            ) || "–"
          : "–";
    }
  };
  return (
    <TableScrollContainer containInlineSize>
      <Table highlightOnHover>
        <TableHeader>
          <TableRow>
            {columns.map((column) => (
              <TableHead
                key={column}
                miw={
                  column === "title"
                    ? "12rem"
                    : column === "tags"
                      ? "6rem"
                      : undefined
                }
                maw={column === "title" ? "24rem" : undefined}
                style={
                  NOWRAP_REGISTER_COLUMNS.has(column)
                    ? { whiteSpace: "nowrap" }
                    : undefined
                }
              >
                {<OrderByName orderBy={{ type: "system", key: column }} />}
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          {page.documents.map((document) => (
            <TableRow
              key={`${document.resource.workspaceId}:${document.resource.id}`}
            >
              {columns.map((column) => (
                <TableCell
                  key={column}
                  miw={
                    column === "title"
                      ? "12rem"
                      : column === "tags"
                        ? "6rem"
                        : undefined
                  }
                  maw={column === "title" ? "24rem" : undefined}
                  tabular={TABULAR_REGISTER_COLUMNS.has(column)}
                  style={
                    NOWRAP_REGISTER_COLUMNS.has(column)
                      ? { whiteSpace: "nowrap" }
                      : undefined
                  }
                >
                  {value(document, column)}
                </TableCell>
              ))}
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </TableScrollContainer>
  );
}
