// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { DocsService } from "../../../modules/doc";
import { WorkbenchService } from "../../../modules/workbench";
import { useWorkbenchSurfaceScrollViewportOptional } from "../../../modules/workbench/view/workbench-surface-scroll";
import type { WorkbookReader } from "../../../modules/workbook/reader";
import { inferOpenMode } from "../../../utils";
import { useFramework, useService, useServiceOptional } from "@myoxus/infra";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowDownBigIcon,
  ArrowUpBigIcon,
  CopyIcon,
  DeleteIcon,
  DuplicateIcon,
  EditIcon,
  GlobeIcon,
  GridIcon,
  HeaderRowIcon,
  InsertBelowIcon,
  InsertRightIcon,
  MinusIcon,
  MoreHorizontalIcon,
  OpenInNewIcon,
  TableIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Center,
  Divider,
  Group,
  IconButton,
  Loading,
  Menu,
  MenuItem,
  MenuSeparator,
  MyoxusText,
  ReferenceCard,
  Stack,
  ToolbarSurface,
  notify,
} from "@myoxus/ui-facade";
import type { CalcTableBlockModel } from "@virgultum/core/models";
import {
  addressName,
  type WorkbookHost,
  type WorkbookSession,
} from "@virgultum/content/workbook";
import {
  lazy,
  Suspense,
  type MouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  copyOrCutPageBlock,
  deletePageBlock,
  duplicatePageBlock,
  leaveAtomicPageBlock,
} from "../doc-editor/page-block-actions";
import {
  consumeCalcTableFocus,
  consumePageReturnPosition,
  hasCalcTableFocus,
  rangeLabel,
  savePageReturnPosition,
} from "./calc-state";
import {
  EditActions,
  EditProblem,
  EntryField,
  FormulaHelp,
  RetainedDraft,
} from "./entry";
import { WorkbookGrid } from "./grid";
import { useWorkbookSession } from "./index";
import { Results, SavedResult } from "./results";

const CalcPicker = lazy(() => import("./calc-picker"));

const PORTAL_SELECTOR =
  '[role="menu"], [role="listbox"], [data-combobox-dropdown], [data-myoxus-ui-role="menu-content"], [role="dialog"]';
const MIN_HEIGHT = 68;
const MIN_RESIZE_HEIGHT = 96;
const MAX_HEIGHT = 640;

export { rangeLabel } from "./calc-state";

/** One live reader per mounted block. A newly inserted block must reach
 * the server before it can be resolved. Never substitute unscoped reads. */
function linkedHost(
  reader: WorkbookReader,
  readonly: boolean,
  isHistory = false,
): WorkbookHost {
  let opened = false;
  return {
    linked: true,
    writer: readonly || isHistory ? undefined : reader.writer,
    watch(invalidate, signal, offline) {
      reader.watch(invalidate, signal, offline);
      // Membership changes can be silent on an otherwise idle document.
      if (signal.aborted) return;
      const timer = window.setInterval(() => {
        if (opened) invalidate();
      }, 5000);
      signal.addEventListener("abort", () => clearInterval(timer), {
        once: true,
      });
    },
    async info(signal) {
      for (let i = 0; ; i++) {
        try {
          const result = await reader.info(signal);
          opened = true;
          return result;
        } catch (error) {
          if (isHistory || opened || signal.aborted || i === 3) throw error;
          await new Promise((resolve) => setTimeout(resolve, 250 * (i + 1)));
          signal.throwIfAborted();
        }
      }
    },
    range: reader.range.bind(reader),
    formula: reader.formula.bind(reader),
    clipboard: reader.clipboard.bind(reader),
    assist: readonly || isHistory ? undefined : reader.assist.bind(reader),
  };
}

export default function CalcTable({
  model,
  readonly,
  history,
}: {
  model: CalcTableBlockModel;
  readonly: boolean;
  history?: { pageId: string; historyId: string };
}) {
  const docs = useService(DocsService);
  const framework = useFramework();
  const scrollViewport = useWorkbenchSurfaceScrollViewportOptional();
  const cardRef = useRef<HTMLDivElement>(null);
  const {
    workbookId$,
    anchorId$,
    height$,
    includePublicValues$,
    showGridlines$,
    showHeaders$,
  } = model.props;
  const workbookId = useSyncExternalStore(
    (cb) => workbookId$.subscribe(cb),
    () => workbookId$.value,
  );
  const anchorId = useSyncExternalStore(
    (cb) => anchorId$.subscribe(cb),
    () => anchorId$.value,
  );
  const height = useSyncExternalStore(
    (cb) => height$.subscribe(cb),
    () => height$.value,
  );
  const includePublicValues = useSyncExternalStore(
    (cb) => includePublicValues$.subscribe(cb),
    () => Boolean(includePublicValues$.value),
  );
  const showGridlinesProp = useSyncExternalStore(
    (cb) => showGridlines$.subscribe(cb),
    () => showGridlines$.value,
  );
  const showHeadersProp = useSyncExternalStore(
    (cb) => showHeaders$.subscribe(cb),
    () => showHeaders$.value,
  );
  const [generation, reload] = useState(0);
  const [active, setActive] = useState(false);
  const pendingRangeScroll = useRef<"row" | "column" | null>(null);
  const t = useI18n();
  const isHistory = Boolean(history);
  const canMutatePage = !isHistory && !readonly && !model.store.readonly;

  useEffect(() => {
    if (isHistory) return;
    const savedTop = consumePageReturnPosition(model.store.id, model.id);
    if (savedTop === undefined) return;
    const frame = requestAnimationFrame(() => {
      if (scrollViewport?.current) {
        scrollViewport.current.scrollTop = savedTop;
      } else {
        cardRef.current?.scrollIntoView({ block: "nearest" });
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [isHistory, model.id, model.store.id, scrollViewport]);

  const host = useMemo(() => {
    if (!workbookId || !anchorId) return null;
    const reader = docs.workbookReader(
      history?.pageId ?? model.store.id,
      history?.historyId,
      t.language,
      {
        workbookId,
        anchorId,
        blockId: model.id,
      },
    );
    return reader
      ? linkedHost(
          reader,
          isHistory || readonly || model.store.readonly,
          isHistory,
        )
      : null;
  }, [
    model,
    workbookId,
    anchorId,
    docs,
    t.language,
    readonly,
    history,
    isHistory,
  ]);
  const session = useWorkbookSession(host, generation);

  const returnToPage = useCallback(
    (direction: -1 | 1 = 1, remove = false, insertAfter = false) => {
      leaveAtomicPageBlock(
        cardRef.current?.closest<HTMLElement>("[data-page-renderer]") ?? null,
        model,
        direction,
        remove,
        insertAfter,
      );
    },
    [model],
  );

  return (
    <div
      ref={cardRef}
      contentEditable={false}
      data-range-sync-exclude="true"
      tabIndex={-1}
      data-block-id={model.id}
      data-calc-table=""
      onKeyDown={(event) => {
        if (event.target !== cardRef.current) return;
        if (event.key === "Escape") {
          event.preventDefault();
          returnToPage(1, false, false);
          return;
        }
        if (
          canMutatePage &&
          (event.ctrlKey || event.metaKey) &&
          ["z", "y"].includes(event.key.toLowerCase())
        ) {
          event.preventDefault();
          event.stopPropagation();
          if (event.key.toLowerCase() === "y" || event.shiftKey)
            model.store.redo();
          else model.store.undo();
          return;
        }
        if (
          ["Delete", "Backspace", "Enter", "ArrowDown", "ArrowUp"].includes(
            event.key,
          )
        ) {
          event.preventDefault();
          const remove = event.key === "Delete" || event.key === "Backspace";
          if ((remove || event.key === "Enter") && !canMutatePage) return;
          returnToPage(
            event.key === "ArrowUp" || event.key === "Backspace" ? -1 : 1,
            remove,
            event.key === "Enter",
          );
        }
      }}
      onCopy={(event) => {
        if (event.target !== cardRef.current) return;
        event.preventDefault();
        event.stopPropagation();
        const abort = new AbortController();
        void copyOrCutPageBlock(model, "copy", framework, abort.signal)
          .then(() => notify({ title: t["Copied to clipboard"]() }))
          .catch(console.error);
      }}
      onCut={(event) => {
        if (event.target !== cardRef.current || !canMutatePage) return;
        event.preventDefault();
        event.stopPropagation();
        const abort = new AbortController();
        void copyOrCutPageBlock(model, "cut", framework, abort.signal).catch(
          console.error,
        );
      }}
    >
      {session ? (
        <RangeCard
          cardRef={cardRef}
          model={model}
          session={session}
          active={active}
          setActive={setActive}
          pendingRangeScroll={pendingRangeScroll}
          workbookId={workbookId}
          height={height}
          includePublicValues={includePublicValues}
          showGridlinesProp={showGridlinesProp}
          showHeadersProp={showHeadersProp}
          isHistory={isHistory}
          canMutatePage={canMutatePage}
          returnToPage={returnToPage}
          saveReturnScroll={() => {
            savePageReturnPosition(
              model.store.id,
              model.id,
              scrollViewport?.current?.scrollTop ?? 0,
            );
          }}
          retry={() => reload((n) => n + 1)}
        />
      ) : host ? (
        <Loading />
      ) : (
        <MyoxusText>
          {t["com.myoxus.reference.target-unavailable"]()}
        </MyoxusText>
      )}
    </div>
  );
}

function RangeCard({
  cardRef,
  model,
  session,
  active,
  setActive,
  pendingRangeScroll,
  workbookId,
  height,
  includePublicValues,
  showGridlinesProp,
  showHeadersProp,
  isHistory,
  canMutatePage,
  returnToPage,
  saveReturnScroll,
  retry,
}: {
  cardRef: React.RefObject<HTMLDivElement | null>;
  model: CalcTableBlockModel;
  session: WorkbookSession;
  active: boolean;
  setActive: React.Dispatch<React.SetStateAction<boolean>>;
  pendingRangeScroll: React.MutableRefObject<"row" | "column" | null>;
  workbookId: string;
  height?: number;
  includePublicValues: boolean;
  showGridlinesProp?: boolean;
  showHeadersProp?: boolean;
  isHistory: boolean;
  canMutatePage: boolean;
  returnToPage: (
    direction?: -1 | 1,
    remove?: boolean,
    insertAfter?: boolean,
  ) => void;
  saveReturnScroll: () => void;
  retry: () => void;
}) {
  useSyncExternalStore(session.subscribe, session.snapshot);
  const t = useI18n();
  const docs = useService(DocsService);
  const framework = useFramework();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const { info, view, edit } = session;
  const binding = info?.calcTable;
  const [menuOpen, setMenuOpen] = useState(false);
  const [editingRange, setEditingRange] = useState(false);
  const [adjustingRange, setAdjustingRange] = useState(false);
  const rangeAdjustOp = useRef<AbortController | null>(null);
  const [localGridlines, setLocalGridlines] = useState<boolean | undefined>(
    undefined,
  );
  const [localHeaders, setLocalHeaders] = useState<boolean | undefined>(
    undefined,
  );
  const [dragHeight, setDragHeight] = useState<number | null>(null);
  const resizeDrag = useRef<{
    id: number;
    startY: number;
    startHeight: number;
    currentHeight: number;
  } | null>(null);

  const showToolbar = active || edit.guarded || !!edit.problem;

  useEffect(() => {
    if (!active) return;
    const isInside = (target: EventTarget | null) => {
      if (!(target instanceof Element)) return false;
      return Boolean(
        cardRef.current?.contains(target) || target.closest(PORTAL_SELECTOR),
      );
    };
    const onPointerDown = (event: PointerEvent) => {
      if (!isInside(event.target)) setActive(false);
    };
    const onFocusIn = (event: FocusEvent) => {
      if (!isInside(event.target)) setActive(false);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("focusin", onFocusIn, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("focusin", onFocusIn, true);
    };
  }, [active, cardRef, setActive]);

  useEffect(() => {
    const cancelResize = () => {
      if (!resizeDrag.current) return;
      resizeDrag.current = null;
      setDragHeight(null);
    };
    window.addEventListener("blur", cancelResize);
    return () => {
      window.removeEventListener("blur", cancelResize);
      rangeAdjustOp.current?.abort();
      rangeAdjustOp.current = null;
    };
  }, []);

  useEffect(() => {
    const axis = pendingRangeScroll.current;
    if (
      !axis ||
      !binding ||
      !view ||
      !session.viewport ||
      session.viewport.pending
    )
      return;
    pendingRangeScroll.current = null;
    const frame = requestAnimationFrame(() => {
      const grid = cardRef.current?.querySelector<HTMLElement>('[role="grid"]');
      if (!grid) return;
      if (axis === "column") {
        grid.scrollLeft = grid.scrollWidth;
      } else if (axis === "row") {
        grid.scrollTop = grid.scrollHeight;
      }
      if (active) {
        grid.focus({ preventScroll: true });
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [active, binding, cardRef, pendingRangeScroll, session.viewport, view]);

  useEffect(() => {
    if (
      !binding ||
      !view ||
      !session.viewport ||
      session.viewport.pending ||
      !edit.enabled ||
      !hasCalcTableFocus(model.id)
    )
      return;
    consumeCalcTableFocus(model.id);
    // Wait two frames so the closing CalcPicker modal finishes its focus return
    // before focusing the newly created grid at cell A1.
    let inner = 0;
    const outer = requestAnimationFrame(() => {
      inner = requestAnimationFrame(() => {
        const grid =
          cardRef.current?.querySelector<HTMLElement>('[role="grid"]');
        if (!grid) return;
        grid.focus({ preventScroll: true });
        setActive(true);
      });
    });
    return () => {
      cancelAnimationFrame(outer);
      if (inner) cancelAnimationFrame(inner);
    };
  }, [
    model.id,
    binding,
    view,
    session.viewport,
    edit.enabled,
    cardRef,
    setActive,
  ]);

  const moveBlock = useCallback(
    (direction: -1 | 1) => {
      const store = model.store;
      if (!canMutatePage || store.getModelById(model.id) !== model) return;
      const sibling =
        direction < 0 ? store.getPrev(model) : store.getNext(model);
      const parent = sibling && store.getParent(sibling);
      if (!sibling || !parent) return;
      store.captureSync();
      store.moveBlocks([model], parent, sibling, direction < 0);
      store.captureSync();
    },
    [canMutatePage, model],
  );

  const copyBlock = useCallback(() => {
    const abort = new AbortController();
    void copyOrCutPageBlock(model, "copy", framework, abort.signal)
      .then(() => notify({ title: t["Copied to clipboard"]() }))
      .catch(console.error);
  }, [framework, model, t]);

  const commitHeight = useCallback(
    (nextHeight: number) => {
      const store = model.store;
      if (!canMutatePage || store.getModelById(model.id) !== model) return;
      const clamped = Math.max(
        MIN_RESIZE_HEIGHT,
        Math.min(MAX_HEIGHT, Math.round(nextHeight)),
      );
      if (clamped === height) return;
      store.captureSync();
      store.updateBlock(model, { height: clamped });
      store.captureSync();
    },
    [canMutatePage, height, model],
  );

  const effectiveGridlines =
    (canMutatePage
      ? showGridlinesProp
      : (localGridlines ?? showGridlinesProp)) ??
    view?.sheet.gridlines ??
    true;
  const effectiveHeaders =
    (canMutatePage ? showHeadersProp : (localHeaders ?? showHeadersProp)) ??
    true;

  const toggleGridlines = useCallback(() => {
    const next = !effectiveGridlines;
    if (canMutatePage) {
      const store = model.store;
      if (store.getModelById(model.id) !== model) return;
      store.captureSync();
      store.updateBlock(model, { showGridlines: next });
      store.captureSync();
    } else {
      setLocalGridlines(next);
    }
  }, [canMutatePage, effectiveGridlines, model]);

  const toggleHeaders = useCallback(() => {
    const next = !effectiveHeaders;
    if (canMutatePage) {
      const store = model.store;
      if (store.getModelById(model.id) !== model) return;
      store.captureSync();
      store.updateBlock(model, { showHeaders: next });
      store.captureSync();
    } else {
      setLocalHeaders(next);
    }
  }, [canMutatePage, effectiveHeaders, model]);

  const gridlinesLabel = effectiveGridlines
    ? t["com.myoxus.workbook.hide-gridlines"]()
    : t["com.myoxus.workbook.show-gridlines"]();

  const boundSelection = binding?.selection;
  const canAddRow = Boolean(
    canMutatePage &&
    !isHistory &&
    !adjustingRange &&
    !edit.pending &&
    boundSelection &&
    view &&
    info &&
    boundSelection.row + boundSelection.rows < 1_048_576 &&
    (boundSelection.rows + 1) * boundSelection.columns <= 16_384,
  );
  const canAddColumn = Boolean(
    canMutatePage &&
    !isHistory &&
    !adjustingRange &&
    !edit.pending &&
    boundSelection &&
    view &&
    info &&
    boundSelection.column + boundSelection.columns < 16_384 &&
    boundSelection.rows * (boundSelection.columns + 1) <= 16_384,
  );
  const canRemoveRow = Boolean(
    canMutatePage &&
    !isHistory &&
    !adjustingRange &&
    !edit.pending &&
    boundSelection &&
    view &&
    info &&
    boundSelection.rows > 1,
  );
  const canRemoveColumn = Boolean(
    canMutatePage &&
    !isHistory &&
    !adjustingRange &&
    !edit.pending &&
    boundSelection &&
    view &&
    info &&
    boundSelection.columns > 1,
  );

  const adjustRange = useCallback(
    async (deltaRows: number, deltaColumns: number) => {
      if (
        !canMutatePage ||
        isHistory ||
        rangeAdjustOp.current ||
        !boundSelection ||
        !view ||
        !info ||
        edit.pending
      )
        return;
      const nextRows = boundSelection.rows + deltaRows;
      const nextColumns = boundSelection.columns + deltaColumns;
      if (
        nextRows < 1 ||
        nextColumns < 1 ||
        boundSelection.row + nextRows > 1_048_576 ||
        boundSelection.column + nextColumns > 16_384 ||
        nextRows * nextColumns > 16_384
      )
        return;
      const sourceReader = docs.workbookReader(
        workbookId,
        undefined,
        t.language,
      );
      if (!sourceReader) return;
      const controller = new AbortController();
      rangeAdjustOp.current = controller;
      setAdjustingRange(true);
      try {
        const nextAnchorId = await sourceReader.bind(
          {
            pageId: model.store.id,
            revisionId: info.revisionId,
            area: {
              sheetId: view.sheet.id,
              row: boundSelection.row,
              column: boundSelection.column,
              rows: nextRows,
              columns: nextColumns,
            },
          },
          controller.signal,
        );
        if (controller.signal.aborted) return;
        const store = model.store;
        if (store.readonly || store.getModelById(model.id) !== model) return;
        const patch: { anchorId: string; height?: number } = {
          anchorId: nextAnchorId,
        };
        if (height !== undefined && deltaRows !== 0) {
          patch.height = Math.max(
            MIN_RESIZE_HEIGHT,
            Math.min(
              MAX_HEIGHT,
              Math.round(height + deltaRows * view.sheet.defaultRowHeight),
            ),
          );
        }
        store.captureSync();
        if (deltaColumns > 0) {
          pendingRangeScroll.current = "column";
        } else if (deltaRows > 0) {
          pendingRangeScroll.current = "row";
        }
        store.updateBlock(model, patch);
        store.captureSync();
      } catch {
        if (!controller.signal.aborted) {
          notify({ title: t["com.myoxus.calc-table.failed"]() });
        }
      } finally {
        if (!controller.signal.aborted) setAdjustingRange(false);
        rangeAdjustOp.current = null;
      }
    },
    [
      boundSelection,
      canMutatePage,
      docs,
      edit.pending,
      height,
      info,
      isHistory,
      model,
      pendingRangeScroll,
      t,
      view,
      workbookId,
    ],
  );

  const canMoveUp = canMutatePage && Boolean(model.store.getPrev(model));
  const canMoveDown = canMutatePage && Boolean(model.store.getNext(model));

  const blockMenu = (
    <Menu
      rootOptions={{ onOpenChange: setMenuOpen }}
      items={
        <>
          {canMutatePage && (
            <MenuItem
              prefix={<EditIcon />}
              onSelect={() => setEditingRange(true)}
            >
              {t["com.myoxus.calc-table.change-range"]()}
            </MenuItem>
          )}
          {canMutatePage && boundSelection && (
            <>
              <MenuItem
                prefix={<InsertBelowIcon />}
                disabled={!canAddRow}
                onSelect={() => void adjustRange(1, 0)}
              >
                {t["com.myoxus.calc-table.add-row"]()}
              </MenuItem>
              <MenuItem
                prefix={<InsertRightIcon />}
                disabled={!canAddColumn}
                onSelect={() => void adjustRange(0, 1)}
              >
                {t["com.myoxus.calc-table.add-column"]()}
              </MenuItem>
              {boundSelection.rows > 1 && (
                <MenuItem
                  prefix={<MinusIcon />}
                  disabled={!canRemoveRow}
                  onSelect={() => void adjustRange(-1, 0)}
                >
                  {t["com.myoxus.calc-table.remove-row"]()}
                </MenuItem>
              )}
              {boundSelection.columns > 1 && (
                <MenuItem
                  prefix={<MinusIcon />}
                  disabled={!canRemoveColumn}
                  onSelect={() => void adjustRange(0, -1)}
                >
                  {t["com.myoxus.calc-table.remove-column"]()}
                </MenuItem>
              )}
            </>
          )}
          {canMutatePage && <MenuSeparator />}
          <MenuItem
            prefix={<GridIcon />}
            checked={effectiveGridlines}
            onSelect={toggleGridlines}
          >
            {t["com.myoxus.workbook.gridlines"]()}
          </MenuItem>
          <MenuItem
            prefix={<HeaderRowIcon />}
            checked={effectiveHeaders}
            onSelect={toggleHeaders}
          >
            {t["com.myoxus.workbook.headers"]()}
          </MenuItem>
          {canMutatePage && (
            <MenuItem
              prefix={<GlobeIcon />}
              onSelect={() => {
                const store = model.store;
                if (store.getModelById(model.id) !== model) return;
                store.captureSync();
                store.updateBlock(model, {
                  includePublicValues: !includePublicValues,
                });
                store.captureSync();
              }}
            >
              {includePublicValues
                ? t["com.myoxus.calc-table.public-values-exclude"]()
                : t["com.myoxus.calc-table.public-values-include"]()}
            </MenuItem>
          )}
          {(canMoveUp || canMoveDown) && <MenuSeparator />}
          {canMoveUp && (
            <MenuItem
              prefix={<ArrowUpBigIcon />}
              onSelect={() => moveBlock(-1)}
            >
              {t["com.myoxus.editor.slash.move-up"]()}
            </MenuItem>
          )}
          {canMoveDown && (
            <MenuItem
              prefix={<ArrowDownBigIcon />}
              onSelect={() => moveBlock(1)}
            >
              {t["com.myoxus.editor.slash.move-down"]()}
            </MenuItem>
          )}
          <MenuSeparator />
          <MenuItem prefix={<CopyIcon />} onSelect={copyBlock}>
            {t["Copy"]()}
          </MenuItem>
          {canMutatePage && (
            <MenuItem
              prefix={<DuplicateIcon />}
              onSelect={() => {
                duplicatePageBlock(model);
              }}
            >
              {t["com.myoxus.editor.keyboard.duplicate"]()}
            </MenuItem>
          )}
          {canMutatePage && (
            <MenuItem
              type="danger"
              prefix={<DeleteIcon />}
              onSelect={() => {
                deletePageBlock(model);
              }}
            >
              {t["Delete"]()}
            </MenuItem>
          )}
        </>
      }
    >
      <IconButton
        variant="plain"
        aria-label={t["com.myoxus.common.more-actions"]()}
        tooltip={t["com.myoxus.common.more-actions"]()}
        tooltipOptions={{ opened: menuOpen ? false : undefined }}
      >
        <MoreHorizontalIcon />
      </IconButton>
    </Menu>
  );

  const rebindModal = editingRange && (
    <Suspense fallback={null}>
      <CalcPicker
        model={model}
        close={() => setEditingRange(false)}
        rebind={{
          block: model,
          workbookId,
          selection: binding?.selection,
        }}
      />
    </Suspense>
  );

  if (session.error || session.stale)
    return (
      <>
        <ReferenceCard
          size="small"
          title={t["com.myoxus.reference.target-unavailable"]()}
          actions={
            isHistory ? undefined : (
              <Group gap="xs" wrap="nowrap">
                <Button onClick={retry}>{t.Retry()}</Button>
                {blockMenu}
              </Group>
            )
          }
        />
        {rebindModal}
      </>
    );

  if (!binding || !view || !session.viewport)
    return (
      <Center h="6rem">
        <Loading aria-label={t.Loading()} />
      </Center>
    );

  const { selection } = binding;
  const subtitle = selection.name || undefined;

  const open = (event: MouseEvent) => {
    const at = inferOpenMode(event);
    if (at === "active") saveReturnScroll();
    const search = new URLSearchParams({
      sheet: view.sheet.id,
      revision: info.revisionId,
      cell: addressName(view.active),
      range: rangeLabel(selection),
    });
    workbench?.open(
      "/" + encodeURIComponent(workbookId) + "?" + search.toString(),
      { at, show: true },
    );
  };

  const naturalHeight = Math.min(
    480,
    view.rows.length +
      (effectiveHeaders ? 34 : 2) +
      (view.columns.length > session.viewportWidth ? 18 : 0),
  );
  const computedHeight =
    dragHeight ??
    Math.max(MIN_HEIGHT, Math.min(MAX_HEIGHT, height ?? naturalHeight));
  const hasEditActions = edit.enabled && !edit.retained;

  const exitToPage = () => {
    setActive(false);
    returnToPage(1, false, false);
  };

  return (
    <>
      <div
        data-calc-table-active={showToolbar ? "true" : "false"}
        onFocus={(event) => {
          const target = event.target;
          if (
            target instanceof Element &&
            target.closest('[role="grid"], [data-calc-formula-bar]')
          ) {
            setActive(true);
          }
        }}
        onKeyDown={(event) => {
          if (event.key !== "Escape" || event.defaultPrevented) return;
          if (resizeDrag.current) {
            event.preventDefault();
            event.stopPropagation();
            resizeDrag.current = null;
            setDragHeight(null);
            return;
          }
          if (
            menuOpen ||
            event.currentTarget.ownerDocument.querySelector(
              '[role="menu"], [role="listbox"], [data-combobox-dropdown]',
            )
          )
            return;
          if (edit.pending || edit.retained || edit.problem) {
            event.preventDefault();
            event.stopPropagation();
            edit.cancel();
            return;
          }
          if (active) {
            event.preventDefault();
            event.stopPropagation();
            exitToPage();
          }
        }}
      >
        <ReferenceCard
          size="preview"
          orientation="vertical"
          contained
          title={binding.title || t.Untitled()}
          icon={<TableIcon />}
          metadata={subtitle}
          status={<Results session={session} quiet />}
          actions={
            isHistory ? undefined : (
              <Group gap="xs" wrap="nowrap">
                {workbench && (
                  <IconButton
                    variant="plain"
                    aria-label={t["com.myoxus.calc-table.open"]()}
                    tooltip={t["com.myoxus.calc-table.open"]()}
                    data-testid="calc-table-open"
                    onClick={open}
                  >
                    <OpenInNewIcon />
                  </IconButton>
                )}
                {blockMenu}
              </Group>
            )
          }
        >
          <Stack gap={0} miw={0}>
            <Stack gap={0} h={computedHeight} miw={0}>
              <WorkbookGrid
                session={session}
                active={showToolbar}
                gridlines={effectiveGridlines}
                showHeaders={effectiveHeaders}
                onActivate={() => setActive(true)}
                onEscape={exitToPage}
                embeddedActions={
                  isHistory
                    ? undefined
                    : {
                        canAddRow,
                        canAddColumn,
                        canRemoveRow,
                        canRemoveColumn,
                        onAddRow: () => void adjustRange(1, 0),
                        onAddColumn: () => void adjustRange(0, 1),
                        onRemoveRow: () => void adjustRange(-1, 0),
                        onRemoveColumn: () => void adjustRange(0, -1),
                        gridlines: effectiveGridlines,
                        headers: effectiveHeaders,
                        onToggleGridlines: toggleGridlines,
                        onToggleHeaders: toggleHeaders,
                      }
                }
              />
            </Stack>
            {/* Place the active formula bar below the grid so first click and
                double-click never shift cell coordinates under the pointer. */}
            {showToolbar && (
              <Stack gap={0} miw={0} data-calc-formula-bar="">
                <ToolbarSurface
                  justify="flex-start"
                  data-myoxus-ui-role="workbook-formula-bar"
                >
                  <Badge>
                    {addressName(edit.draft?.origin ?? view.active)}
                  </Badge>
                  {hasEditActions && (
                    <>
                      <Divider orientation="vertical" />
                      <EditActions session={session} />
                    </>
                  )}
                  <Divider orientation="vertical" />
                  <EntryField session={session} field="formula" />
                  <SavedResult session={session} />
                  {canMutatePage && !edit.pending && (
                    <>
                      <Divider orientation="vertical" />
                      <IconButton
                        variant="plain"
                        aria-label={t["com.myoxus.calc-table.add-row"]()}
                        tooltip={t["com.myoxus.calc-table.add-row"]()}
                        data-testid="calc-table-add-row"
                        disabled={!canAddRow}
                        onMouseDown={(event) => event.preventDefault()}
                        onClick={() => void adjustRange(1, 0)}
                      >
                        <InsertBelowIcon />
                      </IconButton>
                      <IconButton
                        variant="plain"
                        aria-label={t["com.myoxus.calc-table.add-column"]()}
                        tooltip={t["com.myoxus.calc-table.add-column"]()}
                        data-testid="calc-table-add-column"
                        disabled={!canAddColumn}
                        onMouseDown={(event) => event.preventDefault()}
                        onClick={() => void adjustRange(0, 1)}
                      >
                        <InsertRightIcon />
                      </IconButton>
                    </>
                  )}
                  <Divider orientation="vertical" />
                  <IconButton
                    variant={effectiveGridlines ? "soft" : "plain"}
                    aria-label={gridlinesLabel}
                    aria-pressed={effectiveGridlines}
                    tooltip={gridlinesLabel}
                    data-testid="calc-table-toggle-gridlines"
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={toggleGridlines}
                  >
                    <GridIcon />
                  </IconButton>
                </ToolbarSurface>
                <FormulaHelp session={session} />
                <EditProblem session={session} />
                <RetainedDraft session={session} />
              </Stack>
            )}
            {canMutatePage && (
              <div
                role="separator"
                aria-orientation="horizontal"
                aria-label={t["com.myoxus.calc-table.resize"]()}
                title={t["com.myoxus.calc-table.resize"]()}
                aria-valuemin={MIN_RESIZE_HEIGHT}
                aria-valuemax={MAX_HEIGHT}
                aria-valuenow={Math.round(computedHeight)}
                tabIndex={0}
                className="calc-table-resize-handle"
                data-calc-table-resize=""
                onPointerDown={(event) => {
                  if (event.button !== 0) return;
                  event.preventDefault();
                  event.stopPropagation();
                  event.currentTarget.setPointerCapture(event.pointerId);
                  resizeDrag.current = {
                    id: event.pointerId,
                    startY: event.clientY,
                    startHeight: computedHeight,
                    currentHeight: computedHeight,
                  };
                  setDragHeight(computedHeight);
                }}
                onPointerMove={(event) => {
                  const drag = resizeDrag.current;
                  if (
                    !drag ||
                    drag.id !== event.pointerId ||
                    !event.currentTarget.hasPointerCapture(event.pointerId)
                  )
                    return;
                  const next = Math.max(
                    MIN_RESIZE_HEIGHT,
                    Math.min(
                      MAX_HEIGHT,
                      Math.round(
                        drag.startHeight + event.clientY - drag.startY,
                      ),
                    ),
                  );
                  drag.currentHeight = next;
                  setDragHeight(next);
                }}
                onPointerUp={(event) => {
                  const drag = resizeDrag.current;
                  if (
                    !drag ||
                    drag.id !== event.pointerId ||
                    !event.currentTarget.hasPointerCapture(event.pointerId)
                  )
                    return;
                  event.currentTarget.releasePointerCapture(event.pointerId);
                  const finalHeight = drag.currentHeight;
                  resizeDrag.current = null;
                  setDragHeight(null);
                  commitHeight(finalHeight);
                }}
                onPointerCancel={() => {
                  resizeDrag.current = null;
                  setDragHeight(null);
                }}
                onLostPointerCapture={() => {
                  resizeDrag.current = null;
                  setDragHeight(null);
                }}
                onKeyDown={(event) => {
                  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                    event.preventDefault();
                    event.stopPropagation();
                    commitHeight(
                      computedHeight + (event.key === "ArrowDown" ? 24 : -24),
                    );
                  }
                }}
              />
            )}
          </Stack>
        </ReferenceCard>
      </div>
      {rebindModal}
    </>
  );
}
