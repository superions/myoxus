// SPDX-License-Identifier: AGPL-3.0-or-later

import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { isSupportedSystemPropertyType } from "@myoxus/core/components/system-property-types";
import { OrderByName } from "@myoxus/core/components/explorer/pages-view";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { ExplorerIconService } from "@myoxus/core/modules/explorer-icon/services/explorer-icon";
import { metadataIndexDisplayValue } from "@myoxus/core/modules/document-metadata/utils";
import { TagItem } from "@myoxus/core/components/tags";
import type { CanonicalMetadataKey } from "@myoxus/core/modules/document-metadata/types";
import { formatRegionalDateTime } from "@myoxus/core/modules/i18n";
import { isWorkspaceTagColorRole } from "@myoxus/core/modules/tag/color-role";
import { WorkbenchLink } from "@myoxus/core/modules/workbench";
import type { WorkspaceOverviewQuery } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  DiagramIcon,
  EdgelessIcon,
  FileTextIcon,
  PageIcon,
  PresentationIcon,
  TableIcon,
  TodayIcon,
  TomorrowIcon,
  YesterdayIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  BadgeList,
  BadgeListItem,
  Box,
  Group,
  IconRenderer,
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
import dayjs from "dayjs";
import { useMemo } from "react";
import {
  defaultOverviewRegisterPresentation,
  registerMetadataLookups,
} from "./presentation";

type Page = NonNullable<
  NonNullable<WorkspaceOverviewQuery["workspace"]>["overview"]
>;
type Document = Page["documents"][number];

function renderJournalIcon(
  journalDate: string,
  docDisplayMetaService: DocDisplayMetaService | undefined,
) {
  if (docDisplayMetaService) {
    const JournalIcon = docDisplayMetaService.getJournalIcon(journalDate);
    return <JournalIcon aria-hidden="true" />;
  }
  const day = dayjs(journalDate);
  if (day.isBefore(dayjs(), "day")) return <YesterdayIcon aria-hidden="true" />;
  if (day.isAfter(dayjs(), "day")) return <TomorrowIcon aria-hidden="true" />;
  return <TodayIcon aria-hidden="true" />;
}

/**
 * Resolves the canonical document-type icon for one overview register row
 * without hydrating any editor model. Precedence mirrors `DocDisplayMetaService`
 * while ensuring cold/unhydrated `DocRecord` defaults (`standard` / `page`)
 * never shadow authoritative server-projected `document.metadata`.
 */
function OverviewDocumentIcon({
  document,
  workspaceId,
}: {
  document: Document;
  workspaceId: string;
}) {
  const sameWorkspace = document.resource.workspaceId === workspaceId;
  const docsService = useServiceOptional(DocsService);
  const docDisplayMetaService = useServiceOptional(DocDisplayMetaService);
  const explorerIconService = useServiceOptional(ExplorerIconService);
  const docId = document.resource.id;
  const docRecord = useLiveData(
    useMemo(
      () =>
        sameWorkspace && docsService ? docsService.list.doc$(docId) : null,
      [docId, docsService, sameWorkspace],
    ),
  );
  const customIcon = useLiveData(
    useMemo(
      () =>
        sameWorkspace && explorerIconService
          ? explorerIconService.icon$("doc", docId)
          : null,
      [docId, explorerIconService, sameWorkspace],
    ),
  );
  const liveJournalDate = useLiveData(docRecord?.journalDate$ ?? null);
  const confirmedLiveEditorKind = useLiveData(
    docRecord?.confirmedEditorKind$ ?? null,
  );
  const liveEditorKind = useLiveData(docRecord?.editorKind$ ?? null);
  const livePrimaryMode = useLiveData(docRecord?.primaryMode$ ?? null);
  const liveMeta = useLiveData(docRecord?.meta$ ?? null);

  if (customIcon?.icon) {
    return <IconRenderer data={customIcon.icon} />;
  }

  const serverJournalDate =
    typeof document.metadata?.journalDate === "string" &&
    document.metadata.journalDate
      ? document.metadata.journalDate
      : null;
  const journalDate =
    (typeof liveJournalDate === "string" && liveJournalDate
      ? liveJournalDate
      : null) ?? serverJournalDate;
  if (journalDate) {
    return renderJournalIcon(journalDate, docDisplayMetaService);
  }

  const serverEditorKind = document.metadata?.editorKind?.toLowerCase();
  const effectiveEditorKind =
    confirmedLiveEditorKind ?? serverEditorKind ?? liveEditorKind;
  if (effectiveEditorKind === "workbook") {
    return <TableIcon aria-hidden="true" />;
  }
  if (effectiveEditorKind === "word_document") {
    return <FileTextIcon aria-hidden="true" />;
  }

  const serverPrimaryMode = document.metadata?.primaryMode?.toLowerCase();
  const effectivePrimaryMode =
    livePrimaryMode && livePrimaryMode !== "page"
      ? livePrimaryMode
      : serverPrimaryMode || livePrimaryMode || "page";
  if (effectivePrimaryMode === "presentation") {
    return <PresentationIcon aria-hidden="true" />;
  }

  if (
    liveMeta?.diagramFormat === "mermaid" ||
    liveMeta?.diagramFormat === "bpmn"
  ) {
    return <DiagramIcon aria-hidden="true" />;
  }

  if (effectivePrimaryMode === "edgeless") {
    return <EdgelessIcon aria-hidden="true" />;
  }
  return <PageIcon aria-hidden="true" />;
}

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
  highlightedDocIds,
}: {
  page: Pick<Page, "documents"> & Partial<Pick<Page, "registerPresentation">>;
  displayProperties?: string[];
  workspaceId: string;
  highlightedDocIds?: ReadonlySet<string>;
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
          <Group align="center" gap="xs" miw={0} wrap="nowrap">
            <Box
              component="span"
              display="inline-flex"
              aria-hidden="true"
              style={{
                flexShrink: 0,
                alignItems: "center",
                color: "var(--myoxus-icon-secondary)",
              }}
            >
              <OverviewDocumentIcon
                document={document}
                workspaceId={workspaceId}
              />
            </Box>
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
          {page.documents.map((document) => {
            const isHighlighted = Boolean(
              document.resource.workspaceId === workspaceId &&
              highlightedDocIds?.has(document.resource.id),
            );
            return (
              <TableRow
                key={`${document.resource.workspaceId}:${document.resource.id}`}
                bg={
                  isHighlighted
                    ? "var(--mantine-primary-color-light)"
                    : undefined
                }
                data-highlighted={isHighlighted ? "true" : undefined}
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
            );
          })}
        </TableBody>
      </Table>
    </TableScrollContainer>
  );
}
