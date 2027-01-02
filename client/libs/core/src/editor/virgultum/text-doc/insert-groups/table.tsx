// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { TableIcon } from "@myoxus/icons/react";
import {
  Button,
  Divider,
  Group,
  Input,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
  ToolbarRibbonGroup,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  BODY_STORY_ID,
  CELL_STORY_PREFIX,
  insertParagraph,
  listOrderedStoryBlocks,
  TEXT_DOC_MAX_TABLE_DEPTH,
  WORD_HIGHLIGHT_BY_ID,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import { listDocumentSections } from "@virgultum/content/text-doc/section-ops";
import {
  getTableNestingDepth,
  insertTable,
  type TextDocBorders,
  type TextDocRgb,
} from "@virgultum/content/text-doc/table-ops";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

import {
  focusWordStoryBlock,
  locateActiveWordTable,
} from "../node-renderers/table-view";
import type { TextDocInsertGroupProps } from "./index";

const GRID_MAX_ROWS = 8;
const GRID_MAX_COLS = 8;
const CUSTOM_MAX_ROWS = 20;
const CUSTOM_MAX_COLS = 12;

function buildDefaultTableBorders(): TextDocBorders {
  const raw = WORD_HIGHLIGHT_BY_ID.get("gray50")?.rgb ?? [128, 128, 128];
  const color: TextDocRgb = [raw[0], raw[1], raw[2]];
  const edge = { style: "single" as const, width: 0.5, color };
  return {
    top: edge,
    left: edge,
    bottom: edge,
    right: edge,
    between: edge,
    inside_v: edge,
  };
}

function resolveAvailableTableWidthPt(
  session: TextDocSession,
  targetStoryId: string,
  activeSectionIndex: number,
): number {
  if (targetStoryId.startsWith(CELL_STORY_PREFIX)) {
    // Pass `null` selection so we always measure the enclosing outer cell that
    // owns `targetStoryId`, even if a sibling nested table has a `tableCells` selection.
    const parentCtx = locateActiveWordTable(session.ydoc, targetStoryId, null);
    if (parentCtx) {
      let cellWidth = 0;
      for (
        let c = parentCtx.anchorCell.startColIndex;
        c <= parentCtx.anchorCell.endColIndex;
        c += 1
      ) {
        cellWidth += parentCtx.snapshot.gridCols[c]?.width ?? 72;
      }
      return Math.max(120, Math.round(cellWidth - 14));
    }
    return 240;
  }

  const sections = listDocumentSections(session.ydoc);
  const sec = sections[activeSectionIndex] ?? sections[0];
  if (!sec) return 468;
  const printable =
    sec.props.pageW -
    sec.props.marginLeft -
    sec.props.marginRight -
    sec.props.gutter;
  // Reserve 12pt for table-wrap border/handle breathing room so a freshly
  // inserted full-width table never clips its outer left/right borders inside
  // the `overflow-x: auto` scroll wrapper.
  return Math.max(180, Math.floor(printable - 12));
}

function resolveInsertAfterBlockId(
  session: TextDocSession,
  targetStoryId: string,
): string | undefined {
  const sel = session.selection;
  if (sel && sel.storyId === targetStoryId) {
    if (sel.kind === "text") return sel.focus.blockId;
    if (sel.kind === "object") return sel.blockId;
    return sel.tableBlockId;
  }
  const ordered = listOrderedStoryBlocks(session.ydoc, targetStoryId);
  return ordered[ordered.length - 1]?.blockId;
}

/**
 * Insert -> Table ribbon group (`WD-08a-2`) offering an 8×8 hover/keyboard
 * grid picker (WCAG `role="grid"`/`row`/`gridcell` with roving `tabIndex`) and
 * custom row×column entry, supporting top-level and nested tables up to
 * `TEXT_DOC_MAX_TABLE_DEPTH`.
 */
export function TextDocInsertTableGroup({
  session,
  activeStoryId,
  activeSectionIndex,
  readonly,
}: TextDocInsertGroupProps) {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const [hoverRows, setHoverRows] = useState(3);
  const [hoverCols, setHoverCols] = useState(3);
  const [customRows, setCustomRows] = useState("3");
  const [customCols, setCustomCols] = useState("3");

  const gridRef = useRef<HTMLDivElement>(null);
  const focusRafRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (focusRafRef.current !== null) {
        cancelAnimationFrame(focusRafRef.current);
        focusRafRef.current = null;
      }
    };
  }, []);

  const targetStoryId =
    session.selection?.kind === "tableCells"
      ? session.selection.storyId
      : (session.selection?.storyId ?? activeStoryId ?? BODY_STORY_ID);

  const depth = getTableNestingDepth(session.ydoc, targetStoryId);
  const maxDepthReached = depth >= TEXT_DOC_MAX_TABLE_DEPTH;
  const disabled = readonly || session.readonly || maxDepthReached;

  const commitInsertTable = useCallback(
    (rows: number, cols: number) => {
      if (disabled) return;
      const safeRows = Math.max(1, Math.min(CUSTOM_MAX_ROWS, Math.floor(rows)));
      const safeCols = Math.max(1, Math.min(CUSTOM_MAX_COLS, Math.floor(cols)));
      const widthPt = resolveAvailableTableWidthPt(
        session,
        targetStoryId,
        activeSectionIndex,
      );
      const afterBlockId = resolveInsertAfterBlockId(session, targetStoryId);

      let firstCellStoryId: string | null = null;
      session.transactLocal(() => {
        const res = insertTable(session, targetStoryId, {
          afterBlockId,
          rows: safeRows,
          cols: safeCols,
          width: widthPt,
          props: {
            borders: buildDefaultTableBorders(),
            // [top, left, bottom, right] in pt matching `craft_wordmodel`.
            cellMargins: [4, 6, 4, 6],
            width: widthPt,
            fixed: true,
          },
        });
        firstCellStoryId = res.cellStoryIds[0] ?? null;

        // Keep a trailing paragraph after a body-end table so the author can
        // always click or arrow below the table to resume normal prose.
        if (targetStoryId === BODY_STORY_ID) {
          const blocksAfter = listOrderedStoryBlocks(
            session.ydoc,
            BODY_STORY_ID,
          );
          if (blocksAfter[blocksAfter.length - 1]?.blockId === res.blockId) {
            insertParagraph(session.ydoc, BODY_STORY_ID, {
              afterBlockId: res.blockId,
              origin: session.localOrigin,
            });
          }
        }
      });

      setOpen(false);
      if (firstCellStoryId) {
        const targetCell = firstCellStoryId;
        const firstPara = session
          .getOrderedBlocks(targetCell)
          .find((b) => b.kind === "para");
        if (firstPara) {
          // Commit selection synchronously so contextual Table Ribbon tracks
          // the new cell immediately, then focus once React mounts the cell DOM.
          session.commitSelection({
            kind: "text",
            storyId: targetCell,
            anchor: { blockId: firstPara.blockId, offset: 0 },
            focus: { blockId: firstPara.blockId, offset: 0 },
          });
          if (focusRafRef.current !== null) {
            cancelAnimationFrame(focusRafRef.current);
          }
          focusRafRef.current = requestAnimationFrame(() => {
            focusRafRef.current = null;
            focusWordStoryBlock(session, targetCell, firstPara.blockId, false);
          });
        }
      }
    },
    [activeSectionIndex, disabled, session, targetStoryId],
  );

  const handleGridKeyDown = useCallback(
    (r: number, c: number, event: ReactKeyboardEvent<HTMLButtonElement>) => {
      let nextR = r;
      let nextC = c;
      switch (event.key) {
        case "ArrowRight":
          nextC = Math.min(GRID_MAX_COLS, c + 1);
          break;
        case "ArrowLeft":
          nextC = Math.max(1, c - 1);
          break;
        case "ArrowDown":
          nextR = Math.min(GRID_MAX_ROWS, r + 1);
          break;
        case "ArrowUp":
          nextR = Math.max(1, r - 1);
          break;
        default:
          return;
      }
      event.preventDefault();
      setHoverRows(nextR);
      setHoverCols(nextC);
      const nextBtn = gridRef.current?.querySelector<HTMLButtonElement>(
        `[data-testid="text-doc-table-grid-${nextR}x${nextC}"]`,
      );
      nextBtn?.focus();
    },
    [],
  );

  const parsedCustomRows = Number.parseInt(customRows, 10);
  const parsedCustomCols = Number.parseInt(customCols, 10);
  const customValid =
    Number.isFinite(parsedCustomRows) &&
    parsedCustomRows >= 1 &&
    parsedCustomRows <= CUSTOM_MAX_ROWS &&
    Number.isFinite(parsedCustomCols) &&
    parsedCustomCols >= 1 &&
    parsedCustomCols <= CUSTOM_MAX_COLS;

  const triggerButton = (
    <Button
      size="compact"
      variant="plain"
      prefix={<TableIcon />}
      disabled={disabled}
      data-testid="text-doc-insert-table-btn"
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => {
        if (!disabled) setOpen((prev) => !prev);
      }}
    >
      {t["com.myoxus.editor.slash.table"]()}
    </Button>
  );

  if (maxDepthReached) {
    return (
      <ToolbarRibbonGroup label={t["com.myoxus.editor.slash.table"]()}>
        <Tooltip content={t["com.myoxus.text-doc.table.max-depth"]()}>
          <span>{triggerButton}</span>
        </Tooltip>
      </ToolbarRibbonGroup>
    );
  }

  return (
    <ToolbarRibbonGroup label={t["com.myoxus.editor.slash.table"]()}>
      <Popover
        open={open && !disabled}
        onOpenChange={(next) => {
          if (!disabled) setOpen(next);
        }}
        trapFocus={false}
        returnFocus={false}
        clickOutsideCapture
      >
        <PopoverTarget>{triggerButton}</PopoverTarget>
        <PopoverContent data-testid="text-doc-table-picker-popover">
          <Stack gap="xs" p="xs">
            <MyoxusText
              typographySlot="label-compact"
              data-testid="text-doc-table-picker-label"
            >
              {t["com.myoxus.text-doc.table.dimensions"]({
                rows: String(hoverRows),
                cols: String(hoverCols),
              })}
            </MyoxusText>

            <div
              ref={gridRef}
              className="text-doc-table-picker-grid"
              role="grid"
              aria-label={t["com.myoxus.text-doc.table.insert-title"]()}
              data-testid="text-doc-table-grid-picker"
            >
              {Array.from({ length: GRID_MAX_ROWS }, (_, rowIdx) => {
                const r = rowIdx + 1;
                return (
                  <div key={r} role="row" className="text-doc-table-picker-row">
                    {Array.from({ length: GRID_MAX_COLS }, (_, colIdx) => {
                      const c = colIdx + 1;
                      const highlighted = r <= hoverRows && c <= hoverCols;
                      const isActiveCell = r === hoverRows && c === hoverCols;
                      return (
                        <button
                          key={`${r}x${c}`}
                          type="button"
                          role="gridcell"
                          tabIndex={isActiveCell ? 0 : -1}
                          className="text-doc-table-picker-cell"
                          data-highlighted={highlighted ? "true" : undefined}
                          data-testid={`text-doc-table-grid-${r}x${c}`}
                          aria-label={t["com.myoxus.text-doc.table.dimensions"](
                            {
                              rows: String(r),
                              cols: String(c),
                            },
                          )}
                          onMouseEnter={() => {
                            setHoverRows(r);
                            setHoverCols(c);
                          }}
                          onFocus={() => {
                            setHoverRows(r);
                            setHoverCols(c);
                          }}
                          onKeyDown={(e) => handleGridKeyDown(r, c, e)}
                          onClick={() => commitInsertTable(r, c)}
                        />
                      );
                    })}
                  </div>
                );
              })}
            </div>

            <Divider />

            <Stack gap="xs">
              <MyoxusText typographySlot="caption" tone="secondary">
                {t["com.myoxus.text-doc.table.custom-insert"]()}
              </MyoxusText>
              <Group gap="xs" align="flex-end" wrap="nowrap">
                <Input
                  type="number"
                  size="default"
                  min={1}
                  max={CUSTOM_MAX_ROWS}
                  label={t["com.myoxus.text-doc.table.rows-label"]()}
                  value={customRows}
                  data-testid="text-doc-table-custom-rows"
                  onChange={setCustomRows}
                />
                <Input
                  type="number"
                  size="default"
                  min={1}
                  max={CUSTOM_MAX_COLS}
                  label={t["com.myoxus.text-doc.table.cols-label"]()}
                  value={customCols}
                  data-testid="text-doc-table-custom-cols"
                  onChange={setCustomCols}
                />
                <Button
                  size="compact"
                  variant="primary"
                  disabled={!customValid}
                  data-testid="text-doc-table-custom-insert-btn"
                  onClick={() =>
                    commitInsertTable(parsedCustomRows, parsedCustomCols)
                  }
                >
                  {t["com.myoxus.common.insert"]()}
                </Button>
              </Group>
            </Stack>
          </Stack>
        </PopoverContent>
      </Popover>
    </ToolbarRibbonGroup>
  );
}
