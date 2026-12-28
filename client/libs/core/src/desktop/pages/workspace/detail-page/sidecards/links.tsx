// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  DocumentBacklinksList,
  type DocumentLinksCollapseSignal,
  DocumentOutgoingLinksList,
  useDocumentLinkCounts,
} from "@myoxus/core/components/document-links/document-links-content";
import {
  DocumentUnlinkedMentionsList,
  useDocumentUnlinkedMentions,
} from "@myoxus/core/components/document-links/document-unlinked-mentions";
import { useI18n } from "@myoxus/i18n";
import { CollapseIcon, ExpandIcon } from "@myoxus/icons/react";
import {
  Box,
  DetailPageContextScrollRoot,
  Group,
  IconButton,
  MyoxusText,
  Scrollable,
  SearchInput,
  Stack,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Tooltip,
} from "@myoxus/ui-facade";
import { useCallback, useState } from "react";

const TAB_BACKLINKS = "backlinks";
const TAB_OUTGOING = "outgoing";
const TAB_UNLINKED = "unlinked";

function tabLabel(label: string, count: number | undefined) {
  return count === undefined ? label : `${label} · ${count}`;
}

/**
 * Live dockable document links sidecard exposing backlinks (including database
 * references) and outgoing links with instant search filtering and group fold controls.
 */
export function DocumentLinksSidecard() {
  const t = useI18n();
  const [activeTab, setActiveTab] = useState<string>(TAB_BACKLINKS);
  const [filterQuery, setFilterQuery] = useState("");
  const [collapseSignal, setCollapseSignal] =
    useState<DocumentLinksCollapseSignal>({
      version: 0,
      collapsed: false,
    });
  const { backlinkCount, outgoingCount } = useDocumentLinkCounts(true);
  const unlinked = useDocumentUnlinkedMentions(true);

  const handleToggleCollapseAll = useCallback(() => {
    setCollapseSignal((prev) => ({
      version: prev.version + 1,
      collapsed: !prev.collapsed,
    }));
  }, []);

  const showCollapseToggle =
    activeTab === TAB_BACKLINKS && (backlinkCount ?? 0) > 0;

  return (
    <DetailPageContextScrollRoot data-testid="document-links-sidecard">
      <Stack pb="xs">
        <Tabs
          value={activeTab}
          onChange={(next) => {
            if (next) setActiveTab(next);
          }}
          layout="embedded"
        >
          <TabsList variant="panel" style={{ flexWrap: "nowrap" }}>
            {(
              [
                [
                  TAB_BACKLINKS,
                  "document-links-sidecard-tab-backlinks",
                  tabLabel(
                    t["com.myoxus.document-links.tab.incoming"](),
                    backlinkCount,
                  ),
                  tabLabel(
                    t["com.myoxus.page-properties.backlinks"](),
                    backlinkCount,
                  ),
                ],
                [
                  TAB_OUTGOING,
                  "document-links-sidecard-tab-outgoing",
                  tabLabel(
                    t["com.myoxus.document-links.tab.outgoing"](),
                    outgoingCount,
                  ),
                  tabLabel(
                    t["com.myoxus.page-properties.outgoing-links"](),
                    outgoingCount,
                  ),
                ],
                [
                  TAB_UNLINKED,
                  "document-links-sidecard-tab-unlinked",
                  tabLabel(
                    t["com.myoxus.document-links.tab.mentions"](),
                    unlinked.count,
                  ),
                  tabLabel(
                    t["com.myoxus.document-links.unlinked"](),
                    unlinked.count,
                  ),
                ],
              ] as const
            ).map(([tabValue, testId, label, tooltipLabel]) => (
              <Tooltip
                key={tabValue}
                content={tooltipLabel}
                events={{ hover: true, focus: true, touch: false }}
              >
                <TabsTrigger
                  value={tabValue}
                  variant="panel"
                  data-testid={testId}
                  style={{
                    flex: "0 1 auto",
                    justifyContent: "center",
                    minWidth: 0,
                    paddingInline: "var(--mantine-spacing-xs)",
                    whiteSpace: "nowrap",
                  }}
                >
                  <MyoxusText
                    component="span"
                    tone="inherit"
                    typographySlot="label-compact"
                    style={{ display: "block" }}
                  >
                    {label}
                  </MyoxusText>
                </TabsTrigger>
              </Tooltip>
            ))}
          </TabsList>

          <Group wrap="nowrap" mt="xs">
            <Box miw={0} flex={1}>
              <SearchInput
                block
                clearable
                value={filterQuery}
                onChange={setFilterQuery}
                placeholder={t[
                  "com.myoxus.document-links.filter-placeholder"
                ]()}
                aria-label={t["com.myoxus.document-links.filter-placeholder"]()}
                data-testid="document-links-filter-input"
              />
            </Box>
            {showCollapseToggle ? (
              <IconButton
                size="sm"
                icon={
                  collapseSignal.collapsed ? <ExpandIcon /> : <CollapseIcon />
                }
                aria-label={
                  collapseSignal.collapsed
                    ? t["com.myoxus.common.expand-all"]()
                    : t["com.myoxus.common.collapse-all"]()
                }
                tooltip={
                  collapseSignal.collapsed
                    ? t["com.myoxus.common.expand-all"]()
                    : t["com.myoxus.common.collapse-all"]()
                }
                onClick={handleToggleCollapseAll}
                data-testid="document-links-collapse-toggle"
              />
            ) : null}
          </Group>

          <Scrollable.Viewport autosize maxHeight="popover">
            <TabsContent layout="stack" value={TAB_BACKLINKS}>
              <DocumentBacklinksList
                filterQuery={filterQuery}
                collapseSignal={collapseSignal}
              />
            </TabsContent>
            <TabsContent layout="stack" value={TAB_OUTGOING}>
              <DocumentOutgoingLinksList filterQuery={filterQuery} />
            </TabsContent>
            <TabsContent layout="stack" value={TAB_UNLINKED}>
              <DocumentUnlinkedMentionsList
                mentions={unlinked.mentions}
                loading={unlinked.loading}
                error={unlinked.error}
                filterQuery={filterQuery}
                onRefresh={unlinked.refresh}
                onMentionLinked={unlinked.removeMention}
              />
            </TabsContent>
          </Scrollable.Viewport>
        </Tabs>
      </Stack>
    </DetailPageContextScrollRoot>
  );
}
