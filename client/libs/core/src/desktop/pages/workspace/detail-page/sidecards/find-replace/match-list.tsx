// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  buildMatchSnippetPage,
  FIND_SNIPPET_PAGE_SIZE,
  type FindGroupKind,
  type FindMatch,
  type FindMatchSnippet,
  type FindSegmentGroup,
} from "@myoxus/core/modules/find-replace";
import { HighlightText } from "@myoxus/core/modules/quicksearch";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowShapeIcon,
  CodeBlockIcon,
  FileTextIcon,
  FrameIcon,
  GroupIcon,
  ImageIcon,
  LockIcon,
  ScrollTextIcon,
  ShapeIcon,
  TableIcon,
  TextIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Box,
  Button,
  Flex,
  Group,
  MyoxusText,
  Scrollable,
  Stack,
  SurfaceListItem,
  SurfaceListItemIcon,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

const SNIPPET_MARK_START = "\uE000";
const SNIPPET_MARK_END = "\uE001";
const AUTO_EXPAND_MAX_ITEMS = 500;

export interface FindReplaceMatchListProps {
  readonly query: string;
  readonly matches: readonly FindMatch[];
  readonly activeIndex: number;
  readonly capped: boolean;
  readonly numberFormatter: Intl.NumberFormat;
  readonly onSelectMatch: (index: number) => void;
}

function sanitizeSnippetMarker(value: string): string {
  return value
    .replaceAll(SNIPPET_MARK_START, "")
    .replaceAll(SNIPPET_MARK_END, "");
}

function formatSnippetForHighlight(snippet: FindMatchSnippet): string {
  const before = sanitizeSnippetMarker(snippet.before);
  const match = sanitizeSnippetMarker(snippet.match);
  const after = sanitizeSnippetMarker(snippet.after);
  const prefix = snippet.truncatedBefore ? `…${before}` : before;
  const suffix = snippet.truncatedAfter ? `${after}…` : after;
  return `${prefix}${SNIPPET_MARK_START}${match}${SNIPPET_MARK_END}${suffix}`;
}

function renderGroupIcon(kind: FindGroupKind) {
  switch (kind) {
    case "frame":
      return <FrameIcon />;
    case "table":
      return <TableIcon />;
    case "code":
      return <CodeBlockIcon />;
    case "caption":
      return <ImageIcon />;
    case "footnote":
      return <ScrollTextIcon />;
    case "shape":
      return <ShapeIcon />;
    case "connector":
      return <ArrowShapeIcon />;
    case "group":
      return <GroupIcon />;
    case "text":
    case "edgeless-text":
      return <TextIcon />;
    default:
      return <FileTextIcon />;
  }
}

function resolveGroupLabel(
  group: FindSegmentGroup,
  t: ReturnType<typeof useI18n>,
): string {
  if (group.label && group.label.length > 0) {
    return group.label;
  }
  switch (group.kind) {
    case "title":
      return t["Title"]();
    case "table":
      return t["com.myoxus.editor.slash.table"]();
    case "code":
      return t["com.myoxus.editor.keyboard.code"]();
    case "caption":
      return t["com.myoxus.editor.toolbar.caption"]();
    case "footnote":
      return t["com.myoxus.office.preview.footnotes"]();
    case "frame":
      return t["com.myoxus.editor.slash.frame"]();
    case "note":
      return t["com.myoxus.keyboardShortcuts.note"]();
    case "shape":
      return t["com.myoxus.editor.toolbar.shape"]();
    case "connector":
      return t["com.myoxus.keyboardShortcuts.connector"]();
    case "group":
      return t["com.myoxus.editor.surface-ref.group"]();
    case "text":
    case "edgeless-text":
      return t["Text"]();
    default:
      return t["com.myoxus.find-replace.matches.group.body"]();
  }
}

/**
 * Clickable, consecutively grouped context-snippet match list mounted inside
 * `FindReplaceSidecard` under the Context Panel `boundedBody` scroll contract.
 * Computes snippets lazily only for the visible paginated window so documents
 * with thousands of matches remain responsive.
 */
export function FindReplaceMatchList({
  query,
  matches,
  activeIndex,
  capped,
  numberFormatter,
  onSelectMatch,
}: FindReplaceMatchListProps) {
  const t = useI18n();
  const [visibleLimit, setVisibleLimit] = useState(FIND_SNIPPET_PAGE_SIZE);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const activeItemRef = useRef<HTMLElement | null>(null);
  const lastQueryRef = useRef(query);

  // Reset pagination only when the search query changes (not during live single
  // replacements while stepping through an already expanded list).
  useEffect(() => {
    if (lastQueryRef.current !== query) {
      lastQueryRef.current = query;
      setVisibleLimit(FIND_SNIPPET_PAGE_SIZE);
    }
  }, [query]);

  // Smoothly reveal the next page when stepping past the current window without
  // mounting thousands of rows on a wrap-around jump to the end of a huge doc.
  useEffect(() => {
    if (activeIndex < visibleLimit) return;
    if (
      activeIndex < visibleLimit + FIND_SNIPPET_PAGE_SIZE &&
      visibleLimit < AUTO_EXPAND_MAX_ITEMS
    ) {
      const nextLimit = Math.min(
        matches.length,
        Math.ceil((activeIndex + 1) / FIND_SNIPPET_PAGE_SIZE) *
          FIND_SNIPPET_PAGE_SIZE,
      );
      if (nextLimit > visibleLimit) {
        setVisibleLimit(nextLimit);
      }
    }
  }, [activeIndex, matches.length, visibleLimit]);

  const page = useMemo(
    () => buildMatchSnippetPage(matches, { limit: visibleLimit }),
    [matches, visibleLimit],
  );

  // Keep the active match visible strictly inside our own bounded viewport so
  // stepping through matches never scrolls the outer document/rail container.
  useEffect(() => {
    const viewport = viewportRef.current;
    const node = activeItemRef.current;
    if (!viewport || !node) return;
    const vpRect = viewport.getBoundingClientRect();
    const itemRect = node.getBoundingClientRect();
    if (vpRect.height <= 0 || itemRect.height <= 0) return;
    if (itemRect.top < vpRect.top) {
      viewport.scrollTop -= vpRect.top - itemRect.top;
    } else if (itemRect.bottom > vpRect.bottom) {
      viewport.scrollTop += itemRect.bottom - vpRect.bottom;
    }
  }, [activeIndex, page.visibleCount]);

  const handleShowMore = useCallback(() => {
    setVisibleLimit((prev) =>
      Math.min(matches.length, prev + FIND_SNIPPET_PAGE_SIZE),
    );
  }, [matches.length]);

  return (
    <Scrollable.Root
      display="flex"
      flex={1}
      flexDirection="column"
      minHeight={0}
      data-testid="find-replace-match-list"
    >
      <Scrollable.Viewport
        ref={viewportRef}
        fill
        scrollbars="y"
        offsetScrollbars="y"
        aria-label={t["com.myoxus.find-replace.matches.list-label"]()}
      >
        <Flex direction="column" pb="xs">
          {page.groups.map((group, groupIndex) => {
            const label = resolveGroupLabel(group.group, t);
            return (
              <Flex
                key={group.key}
                direction="column"
                mt={groupIndex > 0 ? "sm" : undefined}
                data-testid="find-replace-match-group"
              >
                <Group justify="space-between" wrap="nowrap" mb="2xs" px="2xs">
                  <Group wrap="nowrap" miw={0} flex={1}>
                    <SurfaceListItemIcon size="sm" tone="secondary" aria-hidden>
                      {renderGroupIcon(group.group.kind)}
                    </SurfaceListItemIcon>
                    <MyoxusText
                      typographySlot="caption"
                      tone="secondary"
                      truncate
                      title={label}
                      data-testid="find-replace-match-group-label"
                    >
                      {label}
                    </MyoxusText>
                  </Group>
                  <Badge
                    tone="neutral"
                    data-testid="find-replace-match-group-count"
                  >
                    {numberFormatter.format(group.items.length)}
                  </Badge>
                </Group>
                <Flex direction="column" role="group" aria-label={label}>
                  {group.items.map((item, itemIndex) => {
                    const isActive = item.index === activeIndex;
                    return (
                      <Box
                        key={item.match.id}
                        mt={itemIndex > 0 ? "2xs" : undefined}
                      >
                        <SurfaceListItem
                          ref={isActive ? activeItemRef : undefined}
                          component="button"
                          appearance="row"
                          density="compact"
                          layout="column"
                          interactive
                          fullWidth
                          selected={isActive}
                          aria-current={isActive ? "true" : undefined}
                          onClick={() => onSelectMatch(item.index)}
                          data-testid="find-replace-match-item"
                          data-match-index={item.index}
                        >
                          <MyoxusText typographySlot="body-small" lineClamp={2}>
                            <HighlightText
                              text={formatSnippetForHighlight(item.snippet)}
                              start={SNIPPET_MARK_START}
                              end={SNIPPET_MARK_END}
                              truncate={false}
                            />
                          </MyoxusText>
                          {item.match.protected ? (
                            <Group wrap="nowrap">
                              <Badge
                                tone="neutral"
                                prefix={<LockIcon />}
                                data-testid="find-replace-match-protected"
                              >
                                {t[
                                  "com.myoxus.sidebar.document-versions.meta.protected"
                                ]()}
                              </Badge>
                            </Group>
                          ) : null}
                        </SurfaceListItem>
                      </Box>
                    );
                  })}
                </Flex>
              </Flex>
            );
          })}

          {page.hasMore ? (
            <Stack mt="sm" data-testid="find-replace-match-pagination">
              <MyoxusText typographySlot="caption" tone="secondary" ta="center">
                {t["com.myoxus.find-replace.matches.showing"]({
                  visible: numberFormatter.format(page.visibleCount),
                  total: capped
                    ? `${numberFormatter.format(page.totalCount)}+`
                    : numberFormatter.format(page.totalCount),
                })}
              </MyoxusText>
              <Button
                variant="secondary"
                block
                onClick={handleShowMore}
                data-testid="find-replace-show-more"
              >
                {t["com.myoxus.find-replace.matches.show-more"]({
                  remaining: numberFormatter.format(page.remainingCount),
                })}
              </Button>
            </Stack>
          ) : null}
        </Flex>
      </Scrollable.Viewport>
    </Scrollable.Root>
  );
}
