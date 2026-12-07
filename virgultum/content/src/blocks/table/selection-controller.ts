import { computed } from "@preact/signals-core";
import { IS_MOBILE } from "@virgultum/core/primitives/env";
import {
  getAreaByOffsets,
  getTargetIndexByDraggingOffset,
} from "@virgultum/core/utils";
import {
  EditorI18nProvider,
  NotificationProvider,
  editorMessage,
  resolveEditorMessage,
} from "@virgultum/core/services";
import type { UIEventStateContext } from "@virgultum/core/runtime";

import { ColumnMinWidth, DefaultColumnWidth } from "./consts";
import {
  type TableAreaSelection,
  TableSelection,
  TableSelectionData,
} from "./selection-schema";
import type { TableBlockComponent } from "./table-block";
import {
  createColumnDragPreview,
  createRowDragPreview,
  type TableCell,
  TableCellComponentName,
} from "./table-cell";
import { cleanSelection } from "./utils";
const TEXT = "text/plain";
export class SelectionController {
  private activeDragCleanup: (() => void) | null = null;

  constructor(public readonly host: TableBlockComponent) {}

  connect() {
    this.host.disposables.add(() => this.clearActiveDrag());
    this.dragListener();
    this.host.handleEvent("copy", this.onCopy);
    this.host.handleEvent("cut", this.onCut);
    this.host.handleEvent("paste", this.onPaste);
  }

  private clearActiveDrag() {
    const cleanup = this.activeDragCleanup;
    this.activeDragCleanup = null;
    cleanup?.();
  }

  private trackWindowDrag(
    onMove: (event: MouseEvent) => void,
    onEnd: (aborted: boolean) => void,
  ) {
    this.clearActiveDrag();
    const controller = new AbortController();
    let settled = false;
    const finish = (aborted: boolean) => {
      if (settled) return;
      settled = true;
      controller.abort();
      if (this.activeDragCleanup === abortDrag) {
        this.activeDragCleanup = null;
      }
      onEnd(aborted);
    };
    const abortDrag = () => finish(true);
    this.activeDragCleanup = abortDrag;
    window.addEventListener("mousemove", onMove, { signal: controller.signal });
    window.addEventListener("mouseup", () => finish(false), {
      signal: controller.signal,
    });
    window.addEventListener("blur", abortDrag, { signal: controller.signal });
  }
  private get dataManager() {
    return this.host.dataManager;
  }
  private get clipboard() {
    return this.host.std.clipboard;
  }
  private get scale() {
    return this.host.getScale();
  }

  private notifyHeaderRepeatConflict() {
    const i18n = this.host.std.getOptional(EditorI18nProvider) ?? undefined;
    this.host.std
      .getOptional(NotificationProvider)
      ?.toast(
        resolveEditorMessage(
          editorMessage(
            "com.myoxus.editor.table.header-repeat-conflict",
            "Header rows cannot contain repeated template rows.",
          ),
          i18n,
        ),
      );
  }

  private get clipboardCellPadding() {
    const table = this.host.table$.value;
    if (!table) return "";
    const style = getComputedStyle(table);
    return `${style.getPropertyValue("--myoxus-table-cell-padding-block").trim()} ${style.getPropertyValue("--myoxus-table-cell-padding-inline").trim()}`;
  }

  widthAdjust(dragHandle: HTMLElement, event: MouseEvent) {
    event.preventDefault();
    event.stopPropagation();
    const initialX = event.clientX;
    const columnId = dragHandle.dataset["widthAdjustColumnId"];
    if (!columnId) {
      return;
    }
    // Resolve the single column's actual width rather than a spanning cell's
    // combined width so resizing the right edge of a merged cell never inflates
    // one column to the sum of all spanned columns.
    const unmergedCell = Array.from(
      this.host.querySelectorAll<HTMLElement>(
        `[data-table-cell][data-column-id="${columnId}"]`,
      ),
    ).find((td) => {
      const host = td.closest<TableCell>(TableCellComponentName);
      return (host?.colSpan ?? 1) === 1;
    });
    const colIndex = this.dataManager.uiColumns$.value.findIndex(
      (col) => col.columnId === columnId,
    );
    const offsets = unmergedCell ? undefined : this.getDragOffsets();
    const offsetWidth =
      offsets && colIndex >= 0 && colIndex + 1 < offsets.columns.length
        ? offsets.columns[colIndex + 1]! - offsets.columns[colIndex]!
        : undefined;
    const currentWidth =
      unmergedCell?.getBoundingClientRect().width ??
      (offsetWidth !== undefined && offsetWidth > 0
        ? offsetWidth
        : (this.dataManager.uiColumns$.value[colIndex]?.width ??
            DefaultColumnWidth) * this.scale);
    const adjustedWidth = currentWidth / this.scale;
    const onMove = (event: MouseEvent) => {
      this.dataManager.widthAdjustColumnId$.value = columnId;
      this.dataManager.virtualWidth$.value = {
        columnId,
        width: Math.max(
          ColumnMinWidth,
          (event.clientX - initialX) / this.scale + adjustedWidth,
        ),
      };
    };
    this.trackWindowDrag(onMove, (aborted) => {
      const width = this.dataManager.virtualWidth$.value?.width;
      this.dataManager.widthAdjustColumnId$.value = undefined;
      this.dataManager.virtualWidth$.value = undefined;
      if (!aborted && width) {
        this.dataManager.setColumnWidth(columnId, width);
      }
    });
  }
  dragListener() {
    if (IS_MOBILE) {
      return;
    }
    this.host.disposables.addFromEvent(this.host, "mousedown", (event) => {
      if (this.dataManager.readonly$.value) {
        return;
      }
      const target = event.target;
      if (!(target instanceof HTMLElement)) {
        return;
      }
      const widthAdjustColumn = target.closest("[data-width-adjust-column-id]");
      if (widthAdjustColumn instanceof HTMLElement) {
        this.widthAdjust(widthAdjustColumn, event);
        return;
      }
      const columnDragHandle = target.closest("[data-drag-column-id]");
      if (columnDragHandle instanceof HTMLElement) {
        this.columnDrag(columnDragHandle, event);
        return;
      }
      const rowDragHandle = target.closest("[data-drag-row-id]");
      if (rowDragHandle instanceof HTMLElement) {
        this.rowDrag(rowDragHandle, event);
        return;
      }
      this.onDragStart(event);
    });
  }
  startColumnDrag(x: number, columnDragHandle: HTMLElement) {
    const columnId = columnDragHandle.dataset["dragColumnId"];
    if (!columnId) {
      return;
    }
    const cellRect = columnDragHandle
      .closest("[data-table-cell]")
      ?.getBoundingClientRect();
    const containerRect = this.host.getBoundingClientRect();
    if (!cellRect) {
      return;
    }
    const initialDiffX = x - cellRect.left;
    const cells = Array.from(
      this.host.querySelectorAll(
        `[data-table-cell][data-column-id="${columnId}"]`,
      ),
    ).map((td) => td.closest(TableCellComponentName) as TableCell);
    const firstCell = cells[0];
    if (!firstCell) {
      return;
    }
    const draggingIndex = firstCell.columnIndex;
    const columnOffsets = this.getDragOffsets()?.columns;
    if (!columnOffsets || columnOffsets.length < 2) {
      return;
    }
    const columnDragPreview = createColumnDragPreview(cells);
    columnDragPreview.style.top = `${cellRect.top - containerRect.top - 0.5}px`;
    columnDragPreview.style.left = `${cellRect.left - containerRect.left}px`;
    columnDragPreview.style.width = `${cellRect.width}px`;
    this.host.append(columnDragPreview);
    const prevPointerEvents = document.body.style.pointerEvents;
    document.body.style.pointerEvents = "none";
    const onMove = (x: number) => {
      const { targetIndex, isForward } = getTargetIndexByDraggingOffset(
        columnOffsets,
        draggingIndex,
        x - initialDiffX,
      );
      if (targetIndex != null) {
        const indicatorIndex = isForward ? targetIndex + 1 : targetIndex;
        const after = indicatorIndex === 0 ? undefined : indicatorIndex - 1;
        this.dataManager.ui.columnIndicatorIndex$.value =
          this.dataManager.canMoveColumn(draggingIndex, after)
            ? indicatorIndex
            : undefined;
      } else {
        this.dataManager.ui.columnIndicatorIndex$.value = undefined;
      }
      columnDragPreview.style.left = `${x - initialDiffX - containerRect.left}px`;
    };
    const onEnd = (aborted: boolean) => {
      const targetIndex = this.dataManager.ui.columnIndicatorIndex$.value;
      this.dataManager.ui.columnIndicatorIndex$.value = undefined;
      document.body.style.pointerEvents = prevPointerEvents;
      columnDragPreview.remove();
      if (!aborted && targetIndex != null) {
        this.dataManager.moveColumn(
          draggingIndex,
          targetIndex === 0 ? undefined : targetIndex - 1,
        );
      }
    };
    return {
      onMove,
      onEnd,
    };
  }
  columnDrag(columnDragHandle: HTMLElement, event: MouseEvent) {
    let drag:
      | { onMove: (x: number) => void; onEnd: (aborted: boolean) => void }
      | undefined = undefined;
    const initialX = event.clientX;
    const onMove = (event: MouseEvent) => {
      const diffX = event.clientX - initialX;
      if (!drag && Math.abs(diffX) > 10) {
        event.preventDefault();
        event.stopPropagation();
        cleanSelection();
        this.setSelected(undefined);
        drag = this.startColumnDrag(initialX, columnDragHandle);
      }
      drag?.onMove(event.clientX);
    };
    this.trackWindowDrag(onMove, (aborted) => {
      drag?.onEnd(aborted);
    });
  }
  startRowDrag(y: number, rowDragHandle: HTMLElement) {
    const rowId = rowDragHandle.dataset["dragRowId"];
    if (!rowId) {
      return;
    }
    const cellRect = rowDragHandle
      .closest("[data-table-cell]")
      ?.getBoundingClientRect();
    const containerRect = this.host.getBoundingClientRect();
    if (!cellRect) {
      return;
    }
    const initialDiffY = y - cellRect.top;
    const cells = Array.from(
      this.host.querySelectorAll(`[data-table-cell][data-row-id="${rowId}"]`),
    ).map((td) => td.closest(TableCellComponentName) as TableCell);
    const firstCell = cells[0];
    if (!firstCell) {
      return;
    }
    const draggingIndex = firstCell.rowIndex;
    const rowOffsets = this.getDragOffsets()?.rows;
    if (!rowOffsets || rowOffsets.length < 2) {
      return;
    }
    const rowDragPreview = createRowDragPreview(cells);
    rowDragPreview.style.left = `${cellRect.left - containerRect.left}px`;
    rowDragPreview.style.top = `${cellRect.top - containerRect.top - 0.5}px`;
    rowDragPreview.style.height = `${cellRect.height}px`;
    this.host.append(rowDragPreview);
    const prevPointerEvents = document.body.style.pointerEvents;
    document.body.style.pointerEvents = "none";
    const onMove = (y: number) => {
      const { targetIndex, isForward } = getTargetIndexByDraggingOffset(
        rowOffsets,
        draggingIndex,
        y - initialDiffY,
      );
      if (targetIndex != null) {
        const indicatorIndex = isForward ? targetIndex + 1 : targetIndex;
        const after = indicatorIndex === 0 ? undefined : indicatorIndex - 1;
        this.dataManager.ui.rowIndicatorIndex$.value =
          this.dataManager.canMoveRow(draggingIndex, after)
            ? indicatorIndex
            : undefined;
      } else {
        this.dataManager.ui.rowIndicatorIndex$.value = undefined;
      }
      rowDragPreview.style.top = `${y - initialDiffY - containerRect.top}px`;
    };
    const onEnd = (aborted: boolean) => {
      const targetIndex = this.dataManager.ui.rowIndicatorIndex$.value;
      this.dataManager.ui.rowIndicatorIndex$.value = undefined;
      document.body.style.pointerEvents = prevPointerEvents;
      rowDragPreview.remove();
      if (!aborted && targetIndex != null) {
        const after = targetIndex === 0 ? undefined : targetIndex - 1;
        if (
          this.dataManager.canMoveRow(draggingIndex, after) &&
          !this.dataManager.moveRow(draggingIndex, after)
        ) {
          this.notifyHeaderRepeatConflict();
        }
      }
    };
    return {
      onMove,
      onEnd,
    };
  }
  rowDrag(rowDragHandle: HTMLElement, event: MouseEvent) {
    let drag:
      | { onMove: (x: number) => void; onEnd: (aborted: boolean) => void }
      | undefined = undefined;
    const initialY = event.clientY;
    const onMove = (event: MouseEvent) => {
      const diffY = event.clientY - initialY;
      if (!drag && Math.abs(diffY) > 10) {
        event.preventDefault();
        event.stopPropagation();
        cleanSelection();
        this.setSelected(undefined);
        drag = this.startRowDrag(initialY, rowDragHandle);
      }
      drag?.onMove(event.clientY);
    };
    this.trackWindowDrag(onMove, (aborted) => {
      drag?.onEnd(aborted);
    });
  }
  readonly doCopyOrCut = (selection: TableAreaSelection, isCut: boolean) => {
    const { values: cells, clearIfCurrent } =
      this.dataManager.captureArea(selection);
    const active = this.selected$.peek();
    const text = cells.map((row) => row.join("\t")).join("\n");
    const table = document.createElement("table");
    table.style.borderCollapse = "collapse";
    const body = table.createTBody();
    const style = `border: 1px solid var(--myoxus-border-color); padding: ${this.clipboardCellPadding}; min-width: ${DefaultColumnWidth}px; min-height: 22px;`;
    for (const values of cells) {
      const row = body.insertRow();
      for (const value of values) {
        const cell = row.insertCell();
        cell.style.cssText = style;
        cell.textContent = value;
      }
    }

    this.clipboard
      .writeToClipboard((items) => ({
        ...items,
        [TEXT]: text,
        "text/html": table.outerHTML,
      }))
      .then(() => {
        if (isCut && this.host.isConnected && this.selected$.peek() === active)
          clearIfCurrent();
      })
      .catch(console.error);
  };
  onCopy = () => {
    const selection = this.getSelected();
    if (!selection || selection.type !== "area") {
      return false;
    }
    this.doCopyOrCut(selection, false);
    return true;
  };
  onCut = () => {
    const selection = this.getSelected();
    if (!selection || selection.type !== "area") {
      return false;
    }
    this.doCopyOrCut(selection, true);
    return true;
  };
  doPaste = (plainText: string, selection: TableAreaSelection) => {
    this.dataManager.pasteArea(
      selection,
      plainText.split(/\r?\n/).map((line) => line.split("\t")),
    );
  };
  onPaste = (_context: UIEventStateContext) => {
    const event = _context.get("clipboardState").raw;
    event.stopPropagation();
    const clipboardData = event.clipboardData;
    if (!clipboardData) return false;

    const selection = this.getSelected();
    if (!selection || selection.type !== "area") {
      return false;
    }

    try {
      const html = clipboardData.getData("text/html");
      if (html) {
        const parser = new DOMParser();
        const doc = parser.parseFromString(html, "text/html");
        const table = doc.querySelector("table");
        if (table) {
          const rows: string[][] = [];
          for (const tr of table.rows) {
            const rowData: string[] = [];
            for (const cell of tr.cells) rowData.push(cell.textContent ?? "");
            if (rowData.length > 0) {
              rows.push(rowData);
            }
          }
          if (rows.length > 0) {
            this.dataManager.pasteArea(selection, rows);
            return true;
          }
        }
      }

      // If no HTML format or parsing failed, try to read plain text
      const plainText = clipboardData.getData("text/plain");
      if (plainText) {
        this.doPaste(plainText, selection);
        return true;
      }
    } catch (error) {
      console.error("Failed to paste:", error);
    }

    return false;
  };
  /**
   * Computes logical row and column boundary offsets across all rendered cells
   * so merged banner/header rows never collapse drag selection or axis dragging.
   */
  private getDragOffsets(): { rows: number[]; columns: number[] } | undefined {
    const rowDoms = Array.from(this.host.querySelectorAll("tr"));
    if (rowDoms.length === 0) return;

    const rows: number[] = [];
    for (let i = 0; i < rowDoms.length; i++) {
      const rect = rowDoms[i]!.getBoundingClientRect();
      if (i === 0) rows.push(rect.top);
      rows.push(rect.bottom);
    }

    const uiColumns = this.dataManager.uiColumns$.value;
    const colCount = uiColumns.length;
    if (colCount === 0) return;

    const colLefts = Array.from<number | undefined>({ length: colCount });
    const colRights = Array.from<number | undefined>({ length: colCount });
    const spanningCells: Array<{
      start: number;
      span: number;
      left: number;
      right: number;
    }> = [];

    const cellEls =
      this.host.querySelectorAll<HTMLElement>("[data-table-cell]");
    for (const td of cellEls) {
      const host = td.closest<TableCell>(TableCellComponentName);
      if (!host) continue;
      const c = host.columnIndex;
      if (c < 0 || c >= colCount) continue;
      const rect = td.getBoundingClientRect();
      const span = Math.max(1, host.colSpan);
      if (span === 1) {
        if (colLefts[c] === undefined) colLefts[c] = rect.left;
        if (colRights[c] === undefined) colRights[c] = rect.right;
      } else {
        spanningCells.push({
          start: c,
          span,
          left: rect.left,
          right: rect.right,
        });
      }
    }

    // Fill any column that only appears inside merged cells by subtracting
    // already-measured single-column widths and apportioning only the remaining
    // width across unknown columns inside each covering span.
    spanningCells.sort((a, b) => a.span - b.span);
    for (const cell of spanningCells) {
      const end = Math.min(colCount, cell.start + cell.span);
      let remainingWidth = Math.max(0, cell.right - cell.left);
      let unknownWeight = 0;
      const unknownIndices: number[] = [];
      for (let i = cell.start; i < end; i++) {
        if (colLefts[i] !== undefined && colRights[i] !== undefined) {
          remainingWidth = Math.max(
            0,
            remainingWidth - Math.max(0, colRights[i]! - colLefts[i]!),
          );
        } else {
          unknownIndices.push(i);
          unknownWeight += uiColumns[i]?.width ?? DefaultColumnWidth;
        }
      }
      if (unknownIndices.length === 0) continue;
      let cursor = cell.left;
      for (let i = cell.start; i < end; i++) {
        if (colLefts[i] !== undefined && colRights[i] !== undefined) {
          cursor = Math.max(cursor, colRights[i]!);
          continue;
        }
        const weight = uiColumns[i]?.width ?? DefaultColumnWidth;
        const slice =
          unknownWeight > 0
            ? (remainingWidth * weight) / unknownWeight
            : remainingWidth / unknownIndices.length;
        const nextCursor =
          i === end - 1 ? Math.max(cursor, cell.right) : cursor + slice;
        if (colLefts[i] === undefined) colLefts[i] = cursor;
        if (colRights[i] === undefined) colRights[i] = nextCursor;
        cursor = nextCursor;
      }
    }

    const tableRect = this.host.table$.value?.getBoundingClientRect();
    const scale = this.host.getScale() || 1;
    const columns: number[] = [];
    let cursor = colLefts[0] ?? tableRect?.left ?? 0;
    columns.push(cursor);
    for (let i = 0; i < colCount; i++) {
      const fallbackWidth = (uiColumns[i]?.width ?? DefaultColumnWidth) * scale;
      const right = Math.max(cursor, colRights[i] ?? cursor + fallbackWidth);
      columns.push(right);
      cursor = right;
    }

    return { rows, columns };
  }

  onDragStart(event: MouseEvent) {
    const target = event.target;
    if (!(target instanceof HTMLElement)) {
      return;
    }
    const offsets = this.getDragOffsets();
    if (!offsets) return;
    const startX = event.clientX;
    const startY = event.clientY;
    let selected = false;
    const initCell = target.closest("myoxus-table-cell");
    if (!initCell) {
      selected = true;
    }
    const onMove = (event: MouseEvent) => {
      const target = event.target;
      if (target instanceof HTMLElement) {
        const cell = target.closest("myoxus-table-cell");
        if (!selected && initCell === cell) {
          return;
        }
        selected = true;
        const endX = event.clientX;
        const endY = event.clientY;
        const [left, right] = startX > endX ? [endX, startX] : [startX, endX];
        const [top, bottom] = startY > endY ? [endY, startY] : [startY, endY];
        const area = getAreaByOffsets(offsets, top, bottom, left, right);
        this.setSelected(
          this.dataManager.expandAreaForMerges({
            type: "area",
            rowStartIndex: area.top,
            rowEndIndex: area.bottom,
            columnStartIndex: area.left,
            columnEndIndex: area.right,
          }),
        );
      }
    };
    this.trackWindowDrag(onMove, () => {});
  }

  setSelected(
    selection: TableSelectionData | undefined,
    removeNativeSelection = true,
  ) {
    if (selection) {
      const previous = this.getSelected();
      if (TableSelectionData.equals(previous, selection)) {
        return;
      }
      if (removeNativeSelection) {
        getSelection()?.removeAllRanges();
      }
      // Cell selection belongs to the note. The canvas keeps its enclosing
      // surface selection while the user edits or scrolls the table.
      this.host.selection.setGroup("note", [
        new TableSelection({
          blockId: this.host.model.id,
          data: selection,
        }),
      ]);
    } else {
      this.host.selection.setGroup("note", []);
    }
  }
  selected$ = computed(() => this.getSelected());
  getSelected(): TableSelectionData | undefined {
    const selection = this.host.selection.value.find(
      (selection) => selection.blockId === this.host.model.id,
    );
    return selection?.is(TableSelection) ? selection.data : undefined;
  }
}
