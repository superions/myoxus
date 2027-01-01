// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { EditorActionMenu } from "@myoxus/core/editor/view-extensions/editor-view/editor-chrome/action-menu";
import { useI18n } from "@myoxus/i18n";
import {
  BODY_STORY_ID,
  deleteInlineEmbedAtOffset,
  getParagraphDelta,
  getWordDocObjects,
  isCollapsedWordSelection,
  listOrderedStoryBlocks,
  toPlainObject,
  type WordDocSession,
} from "@virgultum/content/word-doc";
import { setFieldLocked } from "@virgultum/content/word-doc/fields-ops";
import {
  deleteWordImage,
  getWordImage,
  insertWordCaption,
  setWordDrawingLink,
  updateWordImage,
  type WordDocWrapMode,
} from "@virgultum/content/word-doc/image-ops";
import {
  checkControlRangeEditability,
  deleteWordShape,
  getWordShape,
  setWordShapeLink,
  updateWordShape,
} from "@virgultum/content/word-doc/objects-ops";
import {
  deleteTable,
  deleteTableColumn,
  deleteTableRow,
  insertTableColumn,
  insertTableRow,
  mergeTableCells,
  readTableSnapshot,
  setColumnWidth,
  setRowHeader,
  splitTableCell,
} from "@virgultum/content/word-doc/table-ops";
import type {
  EditorActionMenuControls,
  SelectionAction,
} from "@virgultum/editor/shared/services";
import { useMemo } from "react";
import { createPortal } from "react-dom";

import {
  findLiveEmbedOffset,
  readObjectEmbedLink,
} from "./node-renderers/image-view";
import {
  type ActiveWordTableContext,
  focusWordStoryBlock,
  isTableRowDeleted,
  locateActiveWordTable,
  pickVisibleCellInRow,
  syncTablePropsWidthToGrid,
} from "./node-renderers/table-view";
import {
  findWordTextLinkSpanAt,
  readSelectedQuoteInDeltaSpace,
  removeWordTextLink,
} from "./selection-ops";
import {
  getSelectedRevisionId,
  setSelectedRevisionId,
} from "./story-decorations/revisions";

const PX_TO_PT = 72 / 96;

const IMAGE_WRAP_MODES: readonly WordDocWrapMode[] = [
  "inline",
  "square",
  "tight",
  "through",
  "topAndBottom",
  "behindText",
  "inFrontOfText",
];

const SHAPE_WRAP_MODES: readonly WordDocWrapMode[] = [
  "inline",
  "square",
  "topAndBottom",
  "behindText",
  "inFrontOfText",
];

export interface WordDocContextMenuLinkTarget {
  readonly href: string;
  readonly storyId: string;
  readonly blockId: string;
  readonly offset: number;
}

export interface WordDocContextMenuObjectTarget {
  readonly objId: string;
  readonly objType: string;
  readonly storyId: string;
  readonly blockId: string;
}

export interface WordDocContextMenuPosition {
  readonly x: number;
  readonly y: number;
  readonly revisionId?: string | null;
  readonly linkTarget?: WordDocContextMenuLinkTarget | null;
  readonly objectTarget?: WordDocContextMenuObjectTarget | null;
  /**
   * True when the right-clicked DOM surface lives inside an inactive/readonly
   * story (e.g. inactive header/footer band, dimmed body during H/F editing,
   * or a tracked-deleted table row).
   */
  readonly targetReadonly?: boolean;
}

export interface WordDocContextMenuProps {
  readonly position: WordDocContextMenuPosition | null;
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly trackChangesLocked?: boolean;
  readonly onClose: (restoreFocus?: boolean) => void;
  readonly onCut: () => void;
  readonly onCopy: () => void;
  readonly onPaste: () => void;
  readonly onToggleMark: (mark: "bold" | "italic" | "underline") => void;
  readonly onClearFormatting: () => void;
  readonly onOpenLinkEditor: (
    position: WordDocContextMenuPosition,
    linkTarget?: WordDocContextMenuLinkTarget | null,
    objectTarget?: WordDocContextMenuObjectTarget | null,
  ) => void;
  readonly onFollowLink: (href: string) => void;
  readonly onOpenTabsDialog: () => void;
  readonly onToggleFieldCodes?: () => void;
  readonly onRefreshPreview?: () => void;
}

function wrapModeLabel(
  t: ReturnType<typeof useI18n>,
  mode: WordDocWrapMode,
): string {
  switch (mode) {
    case "inline":
      return t["com.myoxus.word-doc.image.wrap.inline"]();
    case "square":
      return t["com.myoxus.word-doc.image.wrap.square"]();
    case "tight":
      return t["com.myoxus.word-doc.image.wrap.tight"]();
    case "through":
      return t["com.myoxus.word-doc.image.wrap.through"]();
    case "topAndBottom":
      return t["com.myoxus.word-doc.image.wrap.top-bottom"]();
    case "behindText":
      return t["com.myoxus.word-doc.image.wrap.behind"]();
    case "inFrontOfText":
      return t["com.myoxus.word-doc.image.wrap.in-front"]();
  }
}

function canEditInlineObject(
  session: WordDocSession,
  storyId: string,
  blockId: string,
  objId: string,
  action: "insert" | "delete",
): boolean {
  const live = findLiveEmbedOffset(session.ydoc, storyId, blockId, objId, 0);
  if (!live.found) return false;
  return checkControlRangeEditability(
    session.ydoc,
    storyId,
    blockId,
    live.offset,
    blockId,
    Math.min(live.textLength, live.offset + 1),
    action,
  ).allowed;
}

function scheduleFocusStoryBlock(
  session: WordDocSession,
  storyId: string,
  blockId: string,
  toEndOrOffset: boolean | number = false,
): void {
  requestAnimationFrame(() => {
    focusWordStoryBlock(session, storyId, blockId, toEndOrOffset);
  });
}

function buildTableActions(
  t: ReturnType<typeof useI18n>,
  session: WordDocSession,
  tableCtx: ActiveWordTableContext,
  disabled: boolean,
  runAndClose: (fn: () => void, restoreFocus?: boolean) => () => void,
): SelectionAction[] {
  const {
    parentStoryId,
    tableBlockId,
    snapshot,
    anchorCell,
    anchorRow,
    anchorRowIndex,
    selectedRange,
    selectedRowIds,
    isMultiCell,
  } = tableCtx;

  const visibleRows = snapshot.rows.filter((r) => !isTableRowDeleted(r));
  const canDeleteRow = visibleRows.length > 1;
  const canSplitCell = !disabled && !isTableRowDeleted(anchorRow);
  const canDeleteCol = snapshot.gridCols.length > 1;
  const allSelectedRowsHeader =
    selectedRowIds.length > 0 &&
    selectedRowIds.every((rowId) =>
      Boolean(snapshot.rows.find((r) => r.rowId === rowId)?.props?.header),
    );

  const focusCellStory = (cellStoryId: string, newlyMounted = false) => {
    const firstPara = session
      .getOrderedBlocks(cellStoryId)
      .find((b) => b.kind === "para");
    if (!firstPara) return;
    if (newlyMounted) {
      session.commitSelection({
        kind: "text",
        storyId: cellStoryId,
        anchor: { blockId: firstPara.blockId, offset: 0 },
        focus: { blockId: firstPara.blockId, offset: 0 },
      });
      scheduleFocusStoryBlock(session, cellStoryId, firstPara.blockId, false);
      return;
    }
    focusWordStoryBlock(session, cellStoryId, firstPara.blockId, false);
  };

  const handleInsertRow = (pos: "above" | "below") => {
    if (disabled) return;
    const refRowId =
      pos === "above" ? selectedRange.startRowId : selectedRange.endRowId;
    const res = insertTableRow(session, parentStoryId, tableBlockId, {
      ...(pos === "above"
        ? { beforeRowId: refRowId }
        : { afterRowId: refRowId }),
      likeRowId: refRowId,
    });
    if (!res) return;
    const updatedSnap = readTableSnapshot(
      session.ydoc,
      parentStoryId,
      tableBlockId,
    );
    const targetCell = updatedSnap
      ? pickVisibleCellInRow(updatedSnap, res.rowId)
      : null;
    const nextStoryId = targetCell?.storyId ?? res.cellStoryIds[0];
    if (nextStoryId) {
      focusCellStory(nextStoryId, true);
    }
  };

  const handleInsertCol = (pos: "left" | "right") => {
    if (disabled) return;
    const refColId =
      pos === "left" ? selectedRange.startColId : selectedRange.endColId;
    session.transactLocal(() => {
      insertTableColumn(
        session,
        parentStoryId,
        tableBlockId,
        pos === "left" ? { beforeColId: refColId } : { afterColId: refColId },
      );
      syncTablePropsWidthToGrid(session, parentStoryId, tableBlockId);
    });
  };

  const handleDeleteRow = () => {
    if (disabled || !canDeleteRow) return;
    const rowsToDelete = selectedRowIds.slice(
      0,
      Math.max(0, visibleRows.length - 1),
    );
    if (rowsToDelete.length === 0) return;
    const deletedVisibleIndex = Math.max(
      0,
      visibleRows.findIndex((r) => r.rowId === anchorRow.rowId),
    );
    session.transactLocal(() => {
      for (const rowId of rowsToDelete) {
        deleteTableRow(session, parentStoryId, tableBlockId, rowId);
      }
    });
    const updatedSnap = readTableSnapshot(
      session.ydoc,
      parentStoryId,
      tableBlockId,
    );
    if (!updatedSnap) return;
    const survivingVisible = updatedSnap.rows.filter(
      (r) => !isTableRowDeleted(r),
    );
    const fallbackRow =
      survivingVisible[
        Math.min(deletedVisibleIndex, survivingVisible.length - 1)
      ] ?? survivingVisible[0];
    if (!fallbackRow) return;
    const fallbackCell = pickVisibleCellInRow(updatedSnap, fallbackRow.rowId);
    if (fallbackCell) {
      focusCellStory(fallbackCell.storyId, false);
    }
  };

  const handleDeleteCol = () => {
    if (disabled || !canDeleteCol) return;
    const startIdx = snapshot.gridCols.findIndex(
      (c) => c.colId === selectedRange.startColId,
    );
    const endIdx = snapshot.gridCols.findIndex(
      (c) => c.colId === selectedRange.endColId,
    );
    if (startIdx === -1 || endIdx === -1) return;
    const lo = Math.min(startIdx, endIdx);
    const hi = Math.max(startIdx, endIdx);
    const colIds = snapshot.gridCols
      .slice(lo, hi + 1)
      .map((c) => c.colId)
      .slice(0, Math.max(0, snapshot.gridCols.length - 1));
    if (colIds.length === 0) return;
    session.transactLocal(() => {
      for (const colId of colIds) {
        deleteTableColumn(session, parentStoryId, tableBlockId, colId);
      }
      syncTablePropsWidthToGrid(session, parentStoryId, tableBlockId);
    });
    const updatedSnap = readTableSnapshot(
      session.ydoc,
      parentStoryId,
      tableBlockId,
    );
    if (!updatedSnap) return;
    const survivingVisible = updatedSnap.rows.filter(
      (r) => !isTableRowDeleted(r),
    );
    const preferredRow =
      survivingVisible.find((r) => r.rowId === anchorRow.rowId) ??
      survivingVisible[Math.min(anchorRowIndex, survivingVisible.length - 1)] ??
      survivingVisible[0];
    if (!preferredRow) return;
    const preferredRowCells = (
      updatedSnap.cellsByRow.get(preferredRow.rowId) ?? []
    ).filter((c) => c.vmerge !== "continue");
    const targetColIdx = Math.min(lo, updatedSnap.gridCols.length - 1);
    const fallbackCell =
      preferredRowCells.find(
        (c) => c.startColIndex <= targetColIdx && c.endColIndex >= targetColIdx,
      ) ??
      preferredRowCells[0] ??
      pickVisibleCellInRow(updatedSnap, preferredRow.rowId);
    if (fallbackCell) {
      focusCellStory(fallbackCell.storyId, true);
    }
  };

  const handleDeleteTable = () => {
    if (disabled) return;
    const blocksBefore = listOrderedStoryBlocks(session.ydoc, parentStoryId);
    const tblIdx = blocksBefore.findIndex((b) => b.blockId === tableBlockId);
    deleteTable(session, parentStoryId, tableBlockId);
    const blocksAfter = listOrderedStoryBlocks(session.ydoc, parentStoryId);
    const nextPara =
      blocksAfter.slice(Math.max(0, tblIdx)).find((b) => b.kind === "para") ??
      blocksAfter
        .slice(0, Math.max(0, tblIdx))
        .reverse()
        .find((b) => b.kind === "para") ??
      blocksAfter.find((b) => b.kind === "para");
    if (nextPara?.kind === "para") {
      scheduleFocusStoryBlock(session, parentStoryId, nextPara.blockId, false);
    } else {
      session.setSelection(null);
    }
  };

  const handleMergeCells = () => {
    if (disabled || !isMultiCell) return;
    const res = mergeTableCells(
      session,
      parentStoryId,
      tableBlockId,
      selectedRange,
    );
    if (res?.storyId) {
      focusCellStory(res.storyId, false);
    }
  };

  const handleQuickSplitCell = () => {
    if (disabled) return;
    const res = splitTableCell(
      session,
      parentStoryId,
      tableBlockId,
      anchorCell.rowId,
      anchorCell.startColId,
      { cols: 2, rows: 1 },
    );
    if (res) {
      focusCellStory(anchorCell.storyId, false);
    }
  };

  const handleDistributeColumns = () => {
    if (disabled || snapshot.gridCols.length < 2) return;
    const totalW = snapshot.gridCols.reduce((sum, c) => sum + c.width, 0);
    const equalW = Math.max(
      24,
      Math.round((totalW / snapshot.gridCols.length) * 10) / 10,
    );
    session.transactLocal(() => {
      for (const col of snapshot.gridCols) {
        setColumnWidth(session, parentStoryId, tableBlockId, col.colId, equalW);
      }
      syncTablePropsWidthToGrid(session, parentStoryId, tableBlockId);
    });
  };

  const handleToggleHeaderRow = () => {
    if (disabled) return;
    const next = !allSelectedRowsHeader;
    session.transactLocal(() => {
      for (const rowId of selectedRowIds) {
        setRowHeader(session, parentStoryId, tableBlockId, rowId, next);
      }
    });
  };

  const handleInsertTableCaption = () => {
    if (disabled) return;
    const res = insertWordCaption(session.ydoc, parentStoryId, tableBlockId, {
      sequenceName: "Table",
      label: t["com.myoxus.editor.slash.table"](),
      separator: ": ",
      captionText: "",
      origin: session.localOrigin,
    });
    scheduleFocusStoryBlock(session, parentStoryId, res.blockId, true);
  };

  const items: SelectionAction[] = [
    {
      id: "word-doc-ctx-table-insert",
      label: t["com.myoxus.editor.context-menu.insert-content"](),
      icon: "PlusIcon",
      showLabel: true,
      disabled,
      control: {
        type: "menu",
        items: [
          {
            id: "word-doc-ctx-table-insert-above",
            label: t["com.myoxus.editor.table.insert-above"](),
            icon: "InsertAboveIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => handleInsertRow("above"), false),
          },
          {
            id: "word-doc-ctx-table-insert-below",
            label: t["com.myoxus.editor.table.insert-below"](),
            icon: "InsertBelowIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => handleInsertRow("below"), false),
          },
          {
            id: "word-doc-ctx-table-insert-left",
            label: t["com.myoxus.editor.table.insert-left"](),
            icon: "InsertLeftIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => handleInsertCol("left")),
          },
          {
            id: "word-doc-ctx-table-insert-right",
            label: t["com.myoxus.editor.table.insert-right"](),
            icon: "InsertRightIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => handleInsertCol("right")),
          },
        ],
      },
    },
  ];

  if (isMultiCell) {
    items.push({
      id: "word-doc-ctx-table-merge",
      label: t["com.myoxus.editor.table.merge-cells"](),
      icon: "TableIcon",
      showLabel: true,
      disabled,
      run: runAndClose(handleMergeCells, false),
    });
  } else {
    items.push({
      id: "word-doc-ctx-table-split",
      label: t["com.myoxus.word-doc.table.split-cell"](),
      icon: "SplitViewIcon",
      showLabel: true,
      disabled: !canSplitCell,
      run: runAndClose(handleQuickSplitCell, false),
    });
  }

  items.push(
    {
      id: "word-doc-ctx-table-delete",
      label: t["Delete"](),
      icon: "DeleteIcon",
      showLabel: true,
      disabled,
      control: {
        type: "menu",
        items: [
          {
            id: "word-doc-ctx-table-delete-row",
            label: t["com.myoxus.word-doc.table.delete-row"](),
            icon: "DeleteIcon",
            showLabel: true,
            disabled: disabled || !canDeleteRow,
            run: runAndClose(handleDeleteRow, false),
          },
          {
            id: "word-doc-ctx-table-delete-col",
            label: t["com.myoxus.word-doc.table.delete-column"](),
            icon: "DeleteIcon",
            showLabel: true,
            disabled: disabled || !canDeleteCol,
            run: runAndClose(handleDeleteCol, false),
          },
          {
            id: "word-doc-ctx-table-delete-table",
            label: t["com.myoxus.word-doc.table.delete-table"](),
            icon: "DeleteIcon",
            showLabel: true,
            variant: "destructive",
            disabled,
            run: runAndClose(handleDeleteTable, false),
          },
        ],
      },
    },
    {
      id: "word-doc-ctx-table-header-row",
      label: t["com.myoxus.word-doc.table.repeat-header"](),
      icon: "TableIcon",
      showLabel: true,
      active: allSelectedRowsHeader,
      disabled,
      run: runAndClose(handleToggleHeaderRow),
    },
    {
      id: "word-doc-ctx-table-distribute-cols",
      label: t["com.myoxus.editor.table.distribute-columns"](),
      icon: "DistributeHorizontalIcon",
      showLabel: true,
      disabled: disabled || snapshot.gridCols.length < 2,
      run: runAndClose(handleDistributeColumns),
    },
    {
      id: "word-doc-ctx-table-caption",
      label: t["com.myoxus.word-doc.table.caption-insert"](),
      icon: "CaptionIcon",
      showLabel: true,
      disabled,
      run: runAndClose(handleInsertTableCaption, false),
    },
  );

  return items;
}

/**
 * Contextual WordCraft right-click menu reusing `EditorActionMenu` unmodified
 * via standalone `EditorActionMenuControls`, portaled to `document.body` so
 * ancestor transforms never offset viewport coordinates and keyed by anchor
 * position so consecutive right-clicks always re-anchor cleanly.
 *
 * Adapts dynamically to the exact right-clicked canvas target: images,
 * preserved graphics, text boxes/shapes, fields, tables (single cell and
 * multi-cell ranges), hyperlinks, tracked changes, and normal prose.
 */
export function WordDocContextMenu({
  position,
  session,
  activeStoryId,
  readonly,
  trackChangesLocked = false,
  onClose,
  onCut,
  onCopy,
  onPaste,
  onToggleMark,
  onClearFormatting,
  onOpenLinkEditor,
  onFollowLink,
  onOpenTabsDialog,
  onToggleFieldCodes,
  onRefreshPreview,
}: WordDocContextMenuProps) {
  const t = useI18n();
  const docDisabled = readonly || session.readonly;
  const targetReadonly = Boolean(position?.targetReadonly);
  const disabled = docDisabled || targetReadonly;
  const hasCommentHook = session.hasNewCommentHook();

  const controls = useMemo<EditorActionMenuControls | null>(() => {
    if (!position) return null;

    const runAndClose =
      (fn: () => void, restoreFocus = true) =>
      () => {
        onClose(restoreFocus);
        fn();
      };

    const newCommentAction: SelectionAction = {
      id: "word-doc-ctx-new-comment",
      label: t["com.myoxus.word-doc.context-menu.new-comment"](),
      icon: "CommentIcon",
      showLabel: true,
      disabled: !hasCommentHook,
      run: runAndClose(() => {
        const quote = readSelectedQuoteInDeltaSpace(session, activeStoryId);
        void session.requestNewComment(quote || undefined);
      }, false),
    };

    const buildObjectLinkGroup = (
      objTarget: WordDocContextMenuObjectTarget,
      objDisabled: boolean,
      removeFn: () => void,
    ): SelectionAction => {
      const delta = getParagraphDelta(
        session.ydoc,
        objTarget.storyId,
        objTarget.blockId,
      );
      const { link } = readObjectEmbedLink(delta, objTarget.objId);
      const linkActions: SelectionAction[] = [];
      if (link) {
        linkActions.push(
          {
            id: "word-doc-ctx-open-link",
            label: link.startsWith("#")
              ? t["com.myoxus.word-doc.fields.bookmark-goto"]()
              : t["com.myoxus.word-doc.fields.follow-link"](),
            icon: "OpenInNewIcon",
            showLabel: true,
            disabled: false,
            run: runAndClose(() => onFollowLink(link), false),
          },
          {
            id: "word-doc-ctx-link",
            label: t["com.myoxus.editor.keyboard.link"](),
            icon: "EditIcon",
            showLabel: true,
            disabled: objDisabled,
            run: runAndClose(
              () => onOpenLinkEditor(position, null, objTarget),
              false,
            ),
          },
          {
            id: "word-doc-ctx-remove-link",
            label: t["com.myoxus.word-doc.image.remove-link"](),
            icon: "UnlinkIcon",
            showLabel: true,
            disabled: objDisabled,
            run: runAndClose(removeFn, false),
          },
        );
      } else {
        linkActions.push({
          id: "word-doc-ctx-link",
          label: t["com.myoxus.editor.keyboard.link"](),
          icon: "LinkIcon",
          showLabel: true,
          disabled: objDisabled,
          run: runAndClose(
            () => onOpenLinkEditor(position, null, objTarget),
            false,
          ),
        });
      }
      return {
        id: "word-doc-ctx-object-link",
        label: "",
        disabled: false,
        actions: linkActions,
      };
    };

    const objTarget = position.objectTarget ?? null;
    const actions: SelectionAction[] = [];

    // 1. Contextual Image menu
    if (objTarget?.objType === "image") {
      const image = getWordImage(session.ydoc, objTarget.objId);
      if (image) {
        const objDisabled =
          disabled ||
          !canEditInlineObject(
            session,
            objTarget.storyId,
            objTarget.blockId,
            objTarget.objId,
            "insert",
          );
        const canDelete =
          !disabled &&
          canEditInlineObject(
            session,
            objTarget.storyId,
            objTarget.blockId,
            objTarget.objId,
            "delete",
          );
        actions.push(
          {
            id: "word-doc-ctx-image-ops",
            label: "",
            disabled: false,
            actions: [
              {
                id: "word-doc-ctx-image-wrap",
                label: t["com.myoxus.word-doc.image.wrap"](),
                icon: "LayoutIcon",
                showLabel: true,
                disabled: objDisabled,
                control: {
                  type: "menu",
                  items: IMAGE_WRAP_MODES.map((mode) => ({
                    id: `word-doc-ctx-image-wrap-${mode}`,
                    label: wrapModeLabel(t, mode),
                    showLabel: true,
                    active: image.float.wrap === mode,
                    disabled: objDisabled,
                    run: runAndClose(() => {
                      updateWordImage(session.ydoc, image.objId, {
                        float: {
                          wrap: mode,
                          ...(mode === "inline" ? { hAlign: undefined } : {}),
                        },
                        origin: session.localOrigin,
                      });
                    }, false),
                  })),
                },
              },
              {
                id: "word-doc-ctx-image-rotate",
                label: t["com.myoxus.word-doc.image.rotate-90"](),
                icon: "RefreshCwIcon",
                showLabel: true,
                disabled: objDisabled,
                run: runAndClose(() => {
                  const nextRot = ((image.float.rot ?? 0) + 90) % 360;
                  updateWordImage(session.ydoc, image.objId, {
                    float: { rot: nextRot },
                    origin: session.localOrigin,
                  });
                }, false),
              },
              {
                id: "word-doc-ctx-image-flip",
                label: t["com.myoxus.word-doc.image.flip-h"](),
                icon: "FlipDirectionIcon",
                showLabel: true,
                disabled: objDisabled,
                run: runAndClose(() => {
                  updateWordImage(session.ydoc, image.objId, {
                    float: { flipH: !image.float.flipH },
                    origin: session.localOrigin,
                  });
                }, false),
              },
              {
                id: "word-doc-ctx-image-caption",
                label: t["com.myoxus.word-doc.table.caption-insert"](),
                icon: "CaptionIcon",
                showLabel: true,
                disabled,
                run: runAndClose(() => {
                  const res = insertWordCaption(
                    session.ydoc,
                    objTarget.storyId,
                    objTarget.blockId,
                    {
                      sequenceName: "Figure",
                      label: t["com.myoxus.word-doc.image.figure-label"](),
                      separator: ": ",
                      captionText: "",
                      origin: session.localOrigin,
                    },
                  );
                  scheduleFocusStoryBlock(
                    session,
                    objTarget.storyId,
                    res.blockId,
                    true,
                  );
                }, false),
              },
              {
                id: "word-doc-ctx-image-reset",
                label: t["com.myoxus.word-doc.image.reset"](),
                icon: "ResetIcon",
                showLabel: true,
                disabled: objDisabled,
                run: runAndClose(() => {
                  updateWordImage(session.ydoc, image.objId, {
                    crop: null,
                    float: {
                      wrap: "inline",
                      rot: 0,
                      flipH: false,
                      flipV: false,
                      hAlign: undefined,
                    },
                    origin: session.localOrigin,
                  });
                }, false),
              },
            ],
          },
          buildObjectLinkGroup(objTarget, objDisabled, () => {
            setWordDrawingLink(
              session.ydoc,
              objTarget.storyId,
              objTarget.blockId,
              objTarget.objId,
              null,
              undefined,
              session.localOrigin,
            );
          }),
          {
            id: "word-doc-ctx-image-footer",
            label: "",
            disabled: false,
            actions: [
              {
                id: "word-doc-ctx-image-delete",
                label: t["com.myoxus.word-doc.image.delete"](),
                icon: "DeleteIcon",
                showLabel: true,
                variant: "destructive",
                disabled: !canDelete,
                run: runAndClose(() => {
                  const removed = deleteWordImage(
                    session.ydoc,
                    objTarget.storyId,
                    objTarget.blockId,
                    image.objId,
                    session.localOrigin,
                  );
                  if (removed) {
                    scheduleFocusStoryBlock(
                      session,
                      objTarget.storyId,
                      objTarget.blockId,
                      false,
                    );
                  }
                }, false),
              },
              newCommentAction,
            ],
          },
        );
      }
    }

    // 2. Contextual Shape / Text Box frame menu (non-freeform editable shapes)
    if (actions.length === 0 && objTarget?.objType === "shape") {
      const shape = getWordShape(session.ydoc, objTarget.objId);
      const isEditableShape =
        shape && !(shape.kind === "freeform" && !shape.storyId);
      if (isEditableShape) {
        const objDisabled =
          disabled ||
          !canEditInlineObject(
            session,
            objTarget.storyId,
            objTarget.blockId,
            objTarget.objId,
            "insert",
          );
        const canDelete =
          !disabled &&
          canEditInlineObject(
            session,
            objTarget.storyId,
            objTarget.blockId,
            objTarget.objId,
            "delete",
          );
        actions.push(
          {
            id: "word-doc-ctx-shape-ops",
            label: "",
            disabled: false,
            actions: [
              {
                id: "word-doc-ctx-shape-wrap",
                label: t["com.myoxus.word-doc.image.wrap"](),
                icon: "LayoutIcon",
                showLabel: true,
                disabled: objDisabled,
                control: {
                  type: "menu",
                  items: SHAPE_WRAP_MODES.map((mode) => ({
                    id: `word-doc-ctx-shape-wrap-${mode}`,
                    label: wrapModeLabel(t, mode),
                    showLabel: true,
                    active: shape.float.wrap === mode,
                    disabled: objDisabled,
                    run: runAndClose(() => {
                      updateWordShape(session.ydoc, shape.objId, {
                        float:
                          mode === "inline"
                            ? {
                                wrap: "inline",
                                hAlign: undefined,
                                x: 0,
                                y: 0,
                              }
                            : { wrap: mode },
                        origin: session.localOrigin,
                      });
                    }, false),
                  })),
                },
              },
            ],
          },
          buildObjectLinkGroup(objTarget, objDisabled, () => {
            setWordShapeLink(
              session.ydoc,
              objTarget.storyId,
              objTarget.blockId,
              objTarget.objId,
              null,
              { origin: session.localOrigin },
            );
          }),
          {
            id: "word-doc-ctx-shape-footer",
            label: "",
            disabled: false,
            actions: [
              {
                id: "word-doc-ctx-shape-delete",
                label: t["com.myoxus.word-doc.shape.delete"](),
                icon: "DeleteIcon",
                showLabel: true,
                variant: "destructive",
                disabled: !canDelete,
                run: runAndClose(() => {
                  const removed = deleteWordShape(
                    session.ydoc,
                    objTarget.storyId,
                    objTarget.blockId,
                    shape.objId,
                    session.localOrigin,
                  );
                  if (removed) {
                    scheduleFocusStoryBlock(
                      session,
                      objTarget.storyId,
                      objTarget.blockId,
                      false,
                    );
                  }
                }, false),
              },
              newCommentAction,
            ],
          },
        );
      }
    }

    // 3. Contextual Preserved Graphic / Group / Freeform menu (strictly non-destructive)
    if (
      actions.length === 0 &&
      objTarget &&
      (objTarget.objType === "graphic" ||
        objTarget.objType === "group" ||
        objTarget.objType === "opaque" ||
        objTarget.objType === "shape")
    ) {
      const preservedGroups: SelectionAction[] = [
        {
          id: "word-doc-ctx-preserved-ops",
          label: "",
          disabled: false,
          actions: [
            {
              id: "word-doc-ctx-preserved-caption",
              label: t["com.myoxus.word-doc.table.caption-insert"](),
              icon: "CaptionIcon",
              showLabel: true,
              disabled,
              run: runAndClose(() => {
                const res = insertWordCaption(
                  session.ydoc,
                  objTarget.storyId,
                  objTarget.blockId,
                  {
                    sequenceName: "Figure",
                    label: t["com.myoxus.word-doc.image.figure-label"](),
                    separator: ": ",
                    captionText: "",
                    origin: session.localOrigin,
                  },
                );
                scheduleFocusStoryBlock(
                  session,
                  objTarget.storyId,
                  res.blockId,
                  true,
                );
              }, false),
            },
          ],
        },
      ];
      if (objTarget.objType !== "opaque") {
        const objDisabled =
          disabled ||
          !canEditInlineObject(
            session,
            objTarget.storyId,
            objTarget.blockId,
            objTarget.objId,
            "insert",
          );
        preservedGroups.push(
          buildObjectLinkGroup(objTarget, objDisabled, () => {
            setWordDrawingLink(
              session.ydoc,
              objTarget.storyId,
              objTarget.blockId,
              objTarget.objId,
              null,
              undefined,
              session.localOrigin,
            );
          }),
        );
      }
      preservedGroups.push({
        id: "word-doc-ctx-preserved-footer",
        label: "",
        disabled: false,
        actions: [newCommentAction],
      });
      actions.push(...preservedGroups);
    }

    // 4. Contextual Field menu (`field` / `fieldStart`)
    if (
      actions.length === 0 &&
      objTarget &&
      (objTarget.objType === "field" || objTarget.objType === "fieldStart")
    ) {
      const rawField = toPlainObject(
        getWordDocObjects(session.ydoc)?.get(objTarget.objId),
      );
      const isLocked = rawField?.locked === true;
      const isSimpleField = objTarget.objType === "field";
      const objDisabled =
        disabled ||
        !canEditInlineObject(
          session,
          objTarget.storyId,
          objTarget.blockId,
          objTarget.objId,
          "insert",
        );
      const canDelete =
        !disabled &&
        isSimpleField &&
        canEditInlineObject(
          session,
          objTarget.storyId,
          objTarget.blockId,
          objTarget.objId,
          "delete",
        );

      const fieldActions: SelectionAction[] = [];
      if (onToggleFieldCodes) {
        fieldActions.push({
          id: "word-doc-ctx-field-toggle-code",
          label: t["com.myoxus.word-doc.fields.code-toggle"](),
          icon: "CodeIcon",
          showLabel: true,
          disabled: false,
          run: runAndClose(onToggleFieldCodes, false),
        });
      }
      fieldActions.push({
        id: "word-doc-ctx-field-lock",
        label: isLocked
          ? t["com.myoxus.editor.context-menu.unlock"]()
          : t["com.myoxus.editor.toolbar.lock"](),
        icon: isLocked ? "UnlockIcon" : "LockIcon",
        showLabel: true,
        disabled: objDisabled,
        run: runAndClose(() => {
          setFieldLocked(
            session.ydoc,
            objTarget.objId,
            !isLocked,
            session.localOrigin,
          );
        }, false),
      });

      const fieldFooter: SelectionAction[] = [];
      if (isSimpleField) {
        fieldFooter.push({
          id: "word-doc-ctx-field-delete",
          label: t["Delete"](),
          icon: "DeleteIcon",
          showLabel: true,
          variant: "destructive",
          disabled: !canDelete,
          run: runAndClose(() => {
            const live = findLiveEmbedOffset(
              session.ydoc,
              objTarget.storyId,
              objTarget.blockId,
              objTarget.objId,
              0,
            );
            if (!live.found) return;
            const removed = deleteInlineEmbedAtOffset(
              session.ydoc,
              objTarget.storyId,
              objTarget.blockId,
              live.offset,
              session.localOrigin,
            );
            if (removed) {
              scheduleFocusStoryBlock(
                session,
                objTarget.storyId,
                objTarget.blockId,
                live.offset,
              );
            }
          }, false),
        });
      }
      fieldFooter.push(newCommentAction);

      actions.push(
        {
          id: "word-doc-ctx-field-ops",
          label: "",
          disabled: false,
          actions: fieldActions,
        },
        {
          id: "word-doc-ctx-field-footer",
          label: "",
          disabled: false,
          actions: fieldFooter,
        },
      );
    }

    // 5. Text, Table Cell, Multi-Cell Table, Hyperlink, and Tracked Change menus
    if (actions.length === 0) {
      const revisionId = position.revisionId?.trim() || null;
      if (revisionId) {
        const revDisabled = docDisabled || trackChangesLocked;
        actions.push({
          id: "word-doc-ctx-revision",
          label: "",
          disabled: false,
          actions: [
            {
              id: "word-doc-ctx-rev-accept",
              label: t["com.myoxus.word-doc.review.accept"](),
              icon: "DoneIcon",
              showLabel: true,
              disabled: revDisabled,
              run: runAndClose(() => {
                const res = session.acceptRevision(revisionId);
                if (getSelectedRevisionId(session) === revisionId) {
                  setSelectedRevisionId(session, null);
                }
                if (res.changed) onRefreshPreview?.();
              }),
            },
            {
              id: "word-doc-ctx-rev-reject",
              label: t["com.myoxus.word-doc.review.reject"](),
              icon: "CloseIcon",
              showLabel: true,
              disabled: revDisabled,
              run: runAndClose(() => {
                const res = session.rejectRevision(revisionId);
                if (getSelectedRevisionId(session) === revisionId) {
                  setSelectedRevisionId(session, null);
                }
                if (res.changed) onRefreshPreview?.();
              }),
            },
          ],
        });
      }

      // Resolve hyperlink target from explicit right-clicked `<a>` or collapsed caret inside a link.
      let resolvedLink: WordDocContextMenuLinkTarget | null =
        position.linkTarget ?? null;
      if (!resolvedLink && !targetReadonly) {
        const sel = session.selection;
        if (sel?.kind === "text" && isCollapsedWordSelection(sel)) {
          const hit = findWordTextLinkSpanAt(
            session,
            sel.storyId,
            sel.focus.blockId,
            sel.focus.offset,
          );
          if (hit) {
            resolvedLink = {
              href: hit.href,
              storyId: sel.storyId,
              blockId: sel.focus.blockId,
              offset: sel.focus.offset,
            };
          }
        }
      }

      if (resolvedLink) {
        const activeLink = resolvedLink;
        const linkSpan = findWordTextLinkSpanAt(
          session,
          activeLink.storyId,
          activeLink.blockId,
          activeLink.offset,
        );
        const linkDisabled =
          disabled ||
          !linkSpan ||
          !checkControlRangeEditability(
            session.ydoc,
            activeLink.storyId,
            activeLink.blockId,
            linkSpan.startOffset,
            activeLink.blockId,
            linkSpan.endOffset,
            "insert",
          ).allowed;
        actions.push({
          id: "word-doc-ctx-link-ops",
          label: "",
          disabled: false,
          actions: [
            {
              id: "word-doc-ctx-open-link",
              label: activeLink.href.startsWith("#")
                ? t["com.myoxus.word-doc.fields.bookmark-goto"]()
                : t["com.myoxus.word-doc.fields.follow-link"](),
              icon: "OpenInNewIcon",
              showLabel: true,
              disabled: false,
              run: runAndClose(() => onFollowLink(activeLink.href), false),
            },
            {
              id: "word-doc-ctx-edit-link",
              label: t["com.myoxus.editor.keyboard.link"](),
              icon: "EditIcon",
              showLabel: true,
              disabled: linkDisabled,
              run: runAndClose(
                () => onOpenLinkEditor(position, activeLink),
                false,
              ),
            },
            {
              id: "word-doc-ctx-remove-link",
              label: t["com.myoxus.word-doc.image.remove-link"](),
              icon: "UnlinkIcon",
              showLabel: true,
              disabled: linkDisabled,
              run: runAndClose(() => {
                removeWordTextLink(
                  session,
                  activeLink.storyId,
                  activeLink.blockId,
                  activeLink.offset,
                );
              }),
            },
          ],
        });
      }

      const tableCtx = targetReadonly
        ? null
        : locateActiveWordTable(
            session.ydoc,
            activeStoryId || BODY_STORY_ID,
            session.selection,
          );

      if (tableCtx?.isMultiCell) {
        actions.push(
          {
            id: "word-doc-ctx-table",
            label: t["com.myoxus.editor.slash.table"](),
            disabled: false,
            actions: buildTableActions(
              t,
              session,
              tableCtx,
              disabled,
              runAndClose,
            ),
          },
          {
            id: "word-doc-ctx-tools",
            label: "",
            disabled: false,
            actions: [newCommentAction],
          },
        );
      } else {
        const formatItems: SelectionAction[] = [
          {
            id: "word-doc-ctx-bold",
            label: t["Bold"](),
            icon: "BoldIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => onToggleMark("bold")),
          },
          {
            id: "word-doc-ctx-italic",
            label: t["com.myoxus.keyboardShortcuts.italic"](),
            icon: "ItalicIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => onToggleMark("italic")),
          },
          {
            id: "word-doc-ctx-underline",
            label: t["com.myoxus.keyboardShortcuts.underline"](),
            icon: "UnderLineIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => onToggleMark("underline")),
          },
          {
            id: "word-doc-ctx-clear-format",
            label: t["com.myoxus.presentation.toolbar.clear-formatting"](),
            icon: "FontIcon",
            showLabel: true,
            disabled,
            run: runAndClose(onClearFormatting),
          },
        ];

        actions.push({
          id: "word-doc-ctx-clipboard",
          label: "",
          disabled: false,
          actions: [
            {
              id: "word-doc-ctx-cut",
              label: t["com.myoxus.context-menu.cut"](),
              icon: "ScissorsIcon",
              showLabel: true,
              disabled,
              run: runAndClose(onCut),
            },
            {
              id: "word-doc-ctx-copy",
              label: t["Copy"](),
              icon: "CopyIcon",
              showLabel: true,
              disabled: false,
              run: runAndClose(onCopy),
            },
            {
              id: "word-doc-ctx-paste",
              label: t["com.myoxus.context-menu.paste"](),
              icon: "PasteIcon",
              showLabel: true,
              disabled,
              run: runAndClose(onPaste),
            },
          ],
        });

        if (tableCtx) {
          actions.push({
            id: "word-doc-ctx-table",
            label: t["com.myoxus.editor.slash.table"](),
            disabled: false,
            actions: buildTableActions(
              t,
              session,
              tableCtx,
              disabled,
              runAndClose,
            ),
          });
          actions.push({
            id: "word-doc-ctx-format-sub-group",
            label: "",
            disabled: false,
            actions: [
              {
                id: "word-doc-ctx-format-sub",
                label: t["com.myoxus.editor.context-menu.format"](),
                icon: "FontIcon",
                showLabel: true,
                disabled,
                control: {
                  type: "menu",
                  items: [
                    ...formatItems,
                    {
                      id: "word-doc-ctx-tabs",
                      label: t["com.myoxus.word-doc.tabs.menu-item"](),
                      icon: "SettingsIcon",
                      showLabel: true,
                      disabled,
                      run: runAndClose(onOpenTabsDialog, false),
                    },
                  ],
                },
              },
              ...(resolvedLink
                ? []
                : [
                    {
                      id: "word-doc-ctx-link",
                      label: t["com.myoxus.editor.keyboard.link"](),
                      icon: "LinkIcon" as const,
                      showLabel: true,
                      disabled,
                      run: runAndClose(
                        () => onOpenLinkEditor(position, null),
                        false,
                      ),
                    },
                  ]),
              newCommentAction,
            ],
          });
        } else {
          actions.push(
            {
              id: "word-doc-ctx-format",
              label: "",
              disabled: false,
              actions: formatItems,
            },
            {
              id: "word-doc-ctx-tools",
              label: "",
              disabled: false,
              actions: [
                ...(resolvedLink
                  ? []
                  : [
                      {
                        id: "word-doc-ctx-link",
                        label: t["com.myoxus.editor.keyboard.link"](),
                        icon: "LinkIcon" as const,
                        showLabel: true,
                        disabled,
                        run: runAndClose(
                          () => onOpenLinkEditor(position, null),
                          false,
                        ),
                      },
                    ]),
                {
                  id: "word-doc-ctx-tabs",
                  label: t["com.myoxus.word-doc.tabs.menu-item"](),
                  icon: "SettingsIcon",
                  showLabel: true,
                  disabled,
                  run: runAndClose(onOpenTabsDialog, false),
                },
                newCommentAction,
              ],
            },
          );
        }
      }
    }

    return {
      label: t["com.myoxus.word-doc.context-menu.label"](),
      actions,
      close: () => onClose(true),
      setAnchor: (node) => {
        if (!node) return;
        Object.assign(node.style, {
          position: "fixed",
          display: "block",
          left: `${position.x * PX_TO_PT}pt`,
          top: `${position.y * PX_TO_PT}pt`,
          width: "0",
          height: "0",
          pointerEvents: "none",
        });
      },
    };
  }, [
    activeStoryId,
    disabled,
    docDisabled,
    hasCommentHook,
    onClearFormatting,
    onClose,
    onCopy,
    onCut,
    onFollowLink,
    onOpenLinkEditor,
    onOpenTabsDialog,
    onPaste,
    onRefreshPreview,
    onToggleFieldCodes,
    onToggleMark,
    position,
    session,
    t,
    targetReadonly,
    trackChangesLocked,
  ]);

  if (!position || !controls) return null;

  const menu = (
    <EditorActionMenu key={`${position.x}:${position.y}`} controls={controls} />
  );

  return typeof document !== "undefined"
    ? createPortal(menu, document.body)
    : menu;
}
