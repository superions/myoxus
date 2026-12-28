// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import {
  ChevronDownIcon,
  ChevronUpIcon,
  CloseIcon,
  DeleteIcon,
  EraserIcon,
  FilterIcon,
  FilterUndoIcon,
  FilteredIcon,
  GroupingIcon,
  HighLightLinearIcon,
  PinIcon,
  PlusIcon,
  ReplaceIcon,
  SearchIcon,
  SortDownIcon,
  SortIcon,
  SortUpIcon,
  UnpinIcon,
} from "@myoxus/icons/react";
import {
  Button,
  Checkbox,
  Divider,
  FormSelect,
  Group,
  IconButton,
  Loading,
  Menu,
  MenuItem,
  MenuSeparator,
  Modal,
  MyoxusSegmentedControl,
  MyoxusText,
  MyoxusTextInput,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
  ToolbarSurface,
} from "@myoxus/ui-facade";
import {
  addressName,
  columnName,
  type CfHighlightOp,
  type CfHighlightPreset,
  type FilterChoices,
  type FindMatch,
  type SortKey,
  type WorkbookSession,
} from "@virgultum/content/workbook";
import { useCallback, useEffect, useRef, useState } from "react";

/** Default OOXML data-bar fill color sent to the server workbook engine. */
const DEFAULT_CF_DATA_BAR_HEX = "#3B82F6";

function keepGridFocus(event: React.MouseEvent) {
  event.preventDefault();
}

// ---------------------------------------------------------------------------
// 1. Merge & Center Ribbon Menu
// ---------------------------------------------------------------------------

export function MergeMenu({
  session,
  disabled,
}: {
  session: WorkbookSession;
  disabled: boolean;
}) {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const { edit } = session;
  const state = edit.formatting;
  const blocked = disabled || Boolean(state.disabled);
  const label = t["com.myoxus.workbook.merge-center"]();
  return (
    <Menu
      contentOptions={{ panelWidth: "comfortable", align: "start" }}
      rootOptions={{ onOpenChange: setOpen }}
      items={
        <>
          <MenuItem
            data-testid="workbook-merge-center-item"
            prefix={<GroupingIcon />}
            disabled={blocked || !state.canMerge}
            onSelect={() => edit.merge("MERGE_CENTER")}
          >
            {t["com.myoxus.workbook.merge-center"]()}
          </MenuItem>
          <MenuItem
            data-testid="workbook-merge-cells-item"
            prefix={<GroupingIcon />}
            disabled={blocked || !state.canMerge}
            onSelect={() => edit.merge("MERGE")}
          >
            {t["com.myoxus.workbook.merge-cells"]()}
          </MenuItem>
          <MenuSeparator />
          <MenuItem
            data-testid="workbook-unmerge-cells-item"
            disabled={blocked || !state.merged}
            onSelect={() => edit.merge("UNMERGE")}
          >
            {t["com.myoxus.workbook.unmerge-cells"]()}
          </MenuItem>
        </>
      }
    >
      <IconButton
        variant={state.merged ? "soft" : "plain"}
        data-testid="workbook-merge"
        aria-label={label}
        aria-pressed={state.merged}
        tooltip={label}
        tooltipOptions={{ opened: open ? false : undefined }}
        disabled={blocked || (!state.canMerge && !state.merged)}
        onMouseDown={keepGridFocus}
      >
        <GroupingIcon />
      </IconButton>
    </Menu>
  );
}

// ---------------------------------------------------------------------------
// 2. Freeze Panes Ribbon Menu
// ---------------------------------------------------------------------------

export function FreezePanesMenu({
  session,
  disabled,
}: {
  session: WorkbookSession;
  disabled: boolean;
}) {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const view = session.view;
  if (!view) return null;
  const { sheet, active } = view;
  const frozen = sheet.frozenRows > 0 || sheet.frozenColumns > 0;
  const canFreezeActive = active.row > 0 || active.column > 0;
  const label = t["com.myoxus.workbook.freeze-panes"]();
  return (
    <Menu
      contentOptions={{ panelWidth: "comfortable", align: "start" }}
      rootOptions={{ onOpenChange: setOpen }}
      items={
        <>
          <MenuItem
            data-testid="workbook-freeze-at-cell"
            prefix={<PinIcon />}
            disabled={disabled || !canFreezeActive}
            onSelect={() => session.edit.freeze(active.row, active.column)}
          >
            {t["com.myoxus.workbook.freeze-at-cell"]({
              cell: addressName(active),
            })}
          </MenuItem>
          <MenuItem
            data-testid="workbook-freeze-top-row"
            prefix={<PinIcon />}
            checked={sheet.frozenRows === 1 && sheet.frozenColumns === 0}
            disabled={disabled}
            onSelect={() => session.edit.freeze(1, 0)}
          >
            {t["com.myoxus.workbook.freeze-top-row"]()}
          </MenuItem>
          <MenuItem
            data-testid="workbook-freeze-first-col"
            prefix={<PinIcon />}
            checked={sheet.frozenRows === 0 && sheet.frozenColumns === 1}
            disabled={disabled}
            onSelect={() => session.edit.freeze(0, 1)}
          >
            {t["com.myoxus.workbook.freeze-first-column"]()}
          </MenuItem>
          <MenuSeparator />
          <MenuItem
            data-testid="workbook-unfreeze-panes"
            prefix={<UnpinIcon />}
            disabled={disabled || !frozen}
            onSelect={() => session.edit.freeze(0, 0)}
          >
            {t["com.myoxus.workbook.unfreeze-panes"]()}
          </MenuItem>
        </>
      }
    >
      <IconButton
        variant={frozen ? "soft" : "plain"}
        data-testid="workbook-freeze-panes"
        aria-label={label}
        aria-pressed={frozen}
        tooltip={label}
        tooltipOptions={{ opened: open ? false : undefined }}
        disabled={disabled}
        onMouseDown={keepGridFocus}
      >
        <PinIcon />
      </IconButton>
    </Menu>
  );
}

// ---------------------------------------------------------------------------
// 3. Conditional Formatting Menu & Highlight Rule Dialog
// ---------------------------------------------------------------------------

export function ConditionalFormatMenu({
  session,
  disabled,
}: {
  session: WorkbookSession;
  disabled: boolean;
}) {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const [dialogOpen, setDialogOpen] = useState(false);
  const view = session.view;
  if (!view) return null;
  const { edit, selection } = session;
  const blocked = disabled || Boolean(edit.formatting.disabled);
  const target = { sheetId: view.sheet.id, ...selection };
  const ruleCount = view.sheet.conditionalFormatCount ?? 0;
  const label = t["com.myoxus.workbook.conditional-formatting"]();

  return (
    <>
      <Menu
        contentOptions={{ panelWidth: "comfortable", align: "start" }}
        rootOptions={{ onOpenChange: setOpen }}
        items={
          <>
            <MenuItem
              data-testid="workbook-cf-highlight-open"
              prefix={<HighLightLinearIcon />}
              disabled={blocked}
              onSelect={() => setDialogOpen(true)}
            >
              {t["com.myoxus.workbook.cf-highlight-rules"]()}
            </MenuItem>
            <MenuSeparator />
            <MenuItem
              data-testid="workbook-cf-color-scale-gyr"
              prefix={
                <span
                  className="workbook-cf-scale-chip"
                  data-cf-scale="gyr"
                  aria-hidden="true"
                />
              }
              disabled={blocked}
              onSelect={() =>
                edit.conditionalFormat({
                  colorScale: { target, preset: "GREEN_YELLOW_RED" },
                })
              }
            >
              {t["com.myoxus.workbook.cf-color-scale-gyr"]()}
            </MenuItem>
            <MenuItem
              data-testid="workbook-cf-color-scale-ryg"
              prefix={
                <span
                  className="workbook-cf-scale-chip"
                  data-cf-scale="ryg"
                  aria-hidden="true"
                />
              }
              disabled={blocked}
              onSelect={() =>
                edit.conditionalFormat({
                  colorScale: { target, preset: "RED_YELLOW_GREEN" },
                })
              }
            >
              {t["com.myoxus.workbook.cf-color-scale-ryg"]()}
            </MenuItem>
            <MenuItem
              data-testid="workbook-cf-color-scale-bwr"
              prefix={
                <span
                  className="workbook-cf-scale-chip"
                  data-cf-scale="bwr"
                  aria-hidden="true"
                />
              }
              disabled={blocked}
              onSelect={() =>
                edit.conditionalFormat({
                  colorScale: { target, preset: "BLUE_WHITE_RED" },
                })
              }
            >
              {t["com.myoxus.workbook.cf-color-scale-bwr"]()}
            </MenuItem>
            <MenuItem
              data-testid="workbook-cf-data-bar"
              prefix={
                <span className="workbook-cf-bar-chip" aria-hidden="true" />
              }
              disabled={blocked}
              onSelect={() =>
                edit.conditionalFormat({
                  dataBar: { target, color: DEFAULT_CF_DATA_BAR_HEX },
                })
              }
            >
              {t["com.myoxus.workbook.cf-data-bar"]()}
            </MenuItem>
            <MenuSeparator />
            <MenuItem
              data-testid="workbook-cf-clear-range"
              prefix={<EraserIcon />}
              disabled={blocked || ruleCount === 0}
              onSelect={() => edit.conditionalFormat({ clearRange: target })}
            >
              {t["com.myoxus.workbook.cf-clear-range"]()}
            </MenuItem>
            <MenuItem
              data-testid="workbook-cf-clear-sheet"
              type="danger"
              prefix={<DeleteIcon />}
              disabled={blocked || ruleCount === 0}
              onSelect={() =>
                edit.conditionalFormat({ clearSheet: view.sheet.id })
              }
            >
              {t["com.myoxus.workbook.cf-clear-sheet"]()}
            </MenuItem>
          </>
        }
      >
        <IconButton
          variant={ruleCount > 0 ? "soft" : "plain"}
          data-testid="workbook-conditional-format"
          aria-label={label}
          tooltip={label}
          tooltipOptions={{ opened: open ? false : undefined }}
          disabled={blocked}
          onMouseDown={keepGridFocus}
        >
          <HighLightLinearIcon />
        </IconButton>
      </Menu>
      {dialogOpen && (
        <HighlightRuleModal
          session={session}
          onClose={() => setDialogOpen(false)}
        />
      )}
    </>
  );
}

function HighlightRuleModal({
  session,
  onClose,
}: {
  session: WorkbookSession;
  onClose: () => void;
}) {
  const t = useI18n();
  const [op, setOp] = useState<CfHighlightOp>("GREATER");
  const [valueA, setValueA] = useState("100");
  const [valueB, setValueB] = useState("500");
  const [preset, setPreset] = useState<CfHighlightPreset>("GREEN");

  const needsValueA = op !== "DUPLICATE";
  const needsValueB = op === "BETWEEN";
  const canApply =
    (!needsValueA || valueA.trim().length > 0) &&
    (!needsValueB || valueB.trim().length > 0);

  const apply = () => {
    const view = session.view;
    if (!view || !canApply) return;
    session.edit.conditionalFormat({
      highlight: {
        target: { sheetId: view.sheet.id, ...session.selection },
        op,
        valueA: needsValueA ? valueA.trim() : null,
        valueB: needsValueB ? valueB.trim() : null,
        preset,
      },
    });
    onClose();
  };

  return (
    <Modal
      open
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
      title={t["com.myoxus.workbook.cf-highlight-rules"]()}
    >
      <Stack gap="sm">
        <FormSelect
          label={t["com.myoxus.workbook.cf-condition"]()}
          value={op}
          onChange={(v) => setOp(v as CfHighlightOp)}
          data={[
            {
              value: "GREATER",
              label: t["com.myoxus.workbook.cf-greater-than"](),
            },
            { value: "LESS", label: t["com.myoxus.workbook.cf-less-than"]() },
            { value: "EQUAL", label: t["com.myoxus.workbook.cf-equal-to"]() },
            {
              value: "NOT_EQUAL",
              label: t["com.myoxus.workbook.cf-not-equal"](),
            },
            { value: "BETWEEN", label: t["com.myoxus.workbook.cf-between"]() },
            {
              value: "CONTAINS_TEXT",
              label: t["com.myoxus.workbook.cf-text-contains"](),
            },
            {
              value: "DUPLICATE",
              label: t["com.myoxus.workbook.cf-duplicate-values"](),
            },
          ]}
        />
        {needsValueA && (
          <Group gap="sm" grow>
            <MyoxusTextInput
              data-autofocus
              data-testid="workbook-cf-value-a"
              label={t["com.myoxus.workbook.cf-value"]()}
              value={valueA}
              onChange={setValueA}
              onEnter={apply}
            />
            {needsValueB && (
              <MyoxusTextInput
                data-testid="workbook-cf-value-b"
                label={t["com.myoxus.workbook.cf-second-value"]()}
                value={valueB}
                onChange={setValueB}
                onEnter={apply}
              />
            )}
          </Group>
        )}
        <Stack gap="xs">
          <MyoxusText typographySlot="body-small" tone="secondary">
            {t["com.myoxus.workbook.cf-style"]()}
          </MyoxusText>
          <MyoxusSegmentedControl
            layout="fluid"
            value={preset}
            onChange={(v) => setPreset(v as CfHighlightPreset)}
            data={[
              {
                value: "RED",
                label: (
                  <span className="workbook-cf-option">
                    <span
                      className="workbook-cf-swatch"
                      data-cf-preset="red"
                      aria-hidden="true"
                    />
                    {t["com.myoxus.editor.table.color.red"]()}
                  </span>
                ),
              },
              {
                value: "YELLOW",
                label: (
                  <span className="workbook-cf-option">
                    <span
                      className="workbook-cf-swatch"
                      data-cf-preset="yellow"
                      aria-hidden="true"
                    />
                    {t["com.myoxus.editor.table.color.yellow"]()}
                  </span>
                ),
              },
              {
                value: "GREEN",
                label: (
                  <span className="workbook-cf-option">
                    <span
                      className="workbook-cf-swatch"
                      data-cf-preset="green"
                      aria-hidden="true"
                    />
                    {t["com.myoxus.editor.table.color.green"]()}
                  </span>
                ),
              },
              {
                value: "BLUE",
                label: (
                  <span className="workbook-cf-option">
                    <span
                      className="workbook-cf-swatch"
                      data-cf-preset="blue"
                      aria-hidden="true"
                    />
                    {t["com.myoxus.editor.table.color.blue"]()}
                  </span>
                ),
              },
            ]}
          />
        </Stack>
        <Group justify="flex-end" mt="xs">
          <Button onClick={onClose}>{t["Cancel"]()}</Button>
          <Button
            variant="primary"
            data-testid="workbook-cf-apply"
            disabled={!canApply}
            onClick={apply}
          >
            {t["Apply"]()}
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}

// ---------------------------------------------------------------------------
// 4. Sort & Filter Ribbon Menu + Custom Sort Modal
// ---------------------------------------------------------------------------

export function SortFilterMenu({
  session,
  disabled,
}: {
  session: WorkbookSession;
  disabled: boolean;
}) {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const [customSortOpen, setCustomSortOpen] = useState(false);
  const view = session.view;
  if (!view) return null;
  const { edit, selection } = session;
  const sheet = view.sheet;
  const activeCol = view.active.column;
  const hasFilter = Boolean(sheet.autoFilter);
  const hasFilteredCols = Boolean(
    sheet.autoFilter && sheet.autoFilter.filteredColumns.length > 0,
  );
  const label = t["com.myoxus.workbook.sort-and-filter"]();

  return (
    <>
      <Menu
        contentOptions={{ panelWidth: "comfortable", align: "start" }}
        rootOptions={{ onOpenChange: setOpen }}
        items={
          <>
            <MenuItem
              data-testid="workbook-sort-asc"
              prefix={<SortUpIcon />}
              disabled={disabled}
              onSelect={() =>
                edit.sort([{ column: activeCol, descending: false }], {
                  autoExpand: true,
                })
              }
            >
              {t["com.myoxus.workbook.sort-asc"]()}
            </MenuItem>
            <MenuItem
              data-testid="workbook-sort-desc"
              prefix={<SortDownIcon />}
              disabled={disabled}
              onSelect={() =>
                edit.sort([{ column: activeCol, descending: true }], {
                  autoExpand: true,
                })
              }
            >
              {t["com.myoxus.workbook.sort-desc"]()}
            </MenuItem>
            <MenuItem
              data-testid="workbook-custom-sort-open"
              prefix={<SortIcon />}
              disabled={disabled}
              onSelect={() => setCustomSortOpen(true)}
            >
              {t["com.myoxus.workbook.custom-sort"]()}
            </MenuItem>
            <MenuSeparator />
            <MenuItem
              data-testid="workbook-filter-toggle"
              prefix={<FilterIcon />}
              checked={hasFilter}
              disabled={disabled}
              onSelect={() =>
                edit.autoFilter({
                  toggle: { sheetId: sheet.id, ...selection },
                })
              }
            >
              {t["com.myoxus.workbook.filter-toggle"]()}
            </MenuItem>
            <MenuItem
              data-testid="workbook-filter-clear-all"
              prefix={<FilterUndoIcon />}
              disabled={disabled || !hasFilteredCols}
              onSelect={() => edit.autoFilter({ clearAll: sheet.id })}
            >
              {t["com.myoxus.workbook.filter-clear-all"]()}
            </MenuItem>
          </>
        }
      >
        <IconButton
          variant={hasFilter ? "soft" : "plain"}
          data-testid="workbook-sort-filter"
          aria-label={label}
          aria-pressed={hasFilter}
          tooltip={label}
          tooltipOptions={{ opened: open ? false : undefined }}
          disabled={disabled}
          onMouseDown={keepGridFocus}
        >
          {hasFilteredCols ? <FilteredIcon /> : <SortIcon />}
        </IconButton>
      </Menu>
      {customSortOpen && (
        <CustomSortModal
          session={session}
          onClose={() => setCustomSortOpen(false)}
        />
      )}
    </>
  );
}

function CustomSortModal({
  session,
  onClose,
}: {
  session: WorkbookSession;
  onClose: () => void;
}) {
  const t = useI18n();
  const view = session.view!;
  const selection = session.selection;
  const isSingle = selection.rows === 1 && selection.columns === 1;
  // Determine candidate columns from selection (or used columns when single cell).
  const firstCol = isSingle ? 0 : selection.column;
  const colCount = isSingle
    ? Math.max(1, Math.min(view.sheet.columnCount || 1, 26))
    : Math.min(selection.columns, 26);
  const headerRow = isSingle ? 0 : selection.row;

  const [hasHeader, setHasHeader] = useState(true);
  const [matchCase, setMatchCase] = useState(false);
  const [levels, setLevels] = useState<SortKey[]>([
    { column: view.active.column, descending: false },
  ]);

  const columnOptions = Array.from({ length: colCount }, (_, idx) => {
    const col = firstCol + idx;
    const headerCell = hasHeader
      ? session.viewport?.cells.find(
          (c) => c.row === headerRow && c.column === col,
        )?.cell?.display
      : undefined;
    const base = t["com.myoxus.workbook.sort-column"]({
      column: columnName(col),
    });
    return {
      value: String(col),
      label: headerCell ? `${base} · ${headerCell}` : base,
    };
  });

  const apply = () => {
    session.edit.sort(levels, {
      hasHeader,
      matchCase,
      autoExpand: isSingle,
    });
    onClose();
  };

  return (
    <Modal
      open
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
      title={t["com.myoxus.workbook.custom-sort"]()}
    >
      <Stack gap="sm">
        <Group gap="md">
          <Checkbox
            checked={hasHeader}
            onChange={(_, checked) => setHasHeader(checked)}
            label={t["com.myoxus.workbook.sort-has-headers"]()}
          />
          <Checkbox
            checked={matchCase}
            onChange={(_, checked) => setMatchCase(checked)}
            label={t["com.myoxus.find-replace.option.match-case"]()}
          />
        </Group>
        {levels.map((level, index) => (
          <Group key={index} gap="xs" align="flex-end" wrap="nowrap">
            <FormSelect
              label={
                index === 0
                  ? t["com.myoxus.workbook.sort-by"]()
                  : t["com.myoxus.workbook.then-by"]()
              }
              value={String(level.column)}
              onChange={(val) =>
                setLevels((prev) =>
                  prev.map((item, i) =>
                    i === index ? { ...item, column: Number(val) } : item,
                  ),
                )
              }
              data={columnOptions}
              style={{ flex: 1 }}
            />
            <MyoxusSegmentedControl
              layout="inline"
              value={level.descending ? "desc" : "asc"}
              onChange={(val) =>
                setLevels((prev) =>
                  prev.map((item, i) =>
                    i === index
                      ? { ...item, descending: val === "desc" }
                      : item,
                  ),
                )
              }
              data={[
                {
                  value: "asc",
                  label: t["com.myoxus.database.view.sort-ascending"](),
                },
                {
                  value: "desc",
                  label: t["com.myoxus.database.view.sort-descending"](),
                },
              ]}
            />
            {levels.length > 1 && (
              <IconButton
                variant="plain"
                aria-label={t["Delete"]()}
                onClick={() =>
                  setLevels((prev) => prev.filter((_, i) => i !== index))
                }
              >
                <DeleteIcon />
              </IconButton>
            )}
          </Group>
        ))}
        {levels.length < 3 && (
          <Group>
            <Button
              variant="plain"
              size="small"
              prefix={<PlusIcon />}
              onClick={() =>
                setLevels((prev) => [
                  ...prev,
                  {
                    column: firstCol + Math.min(prev.length, colCount - 1),
                    descending: false,
                  },
                ])
              }
            >
              {t["com.myoxus.workbook.sort-add-level"]()}
            </Button>
          </Group>
        )}
        <Group justify="flex-end" mt="xs">
          <Button onClick={onClose}>{t["Cancel"]()}</Button>
          <Button
            variant="primary"
            data-testid="workbook-custom-sort-apply"
            onClick={apply}
          >
            {t["Apply"]()}
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}

// ---------------------------------------------------------------------------
// 5. AutoFilter Column Header Dropdown Popover
// ---------------------------------------------------------------------------

export function ColumnFilterButton({
  session,
  column,
  active,
}: {
  session: WorkbookSession;
  column: number;
  active: boolean;
}) {
  const t = useI18n();
  const [opened, setOpened] = useState(false);
  const [loading, setLoading] = useState(false);
  const [choices, setChoices] = useState<FilterChoices | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [includeBlanks, setIncludeBlanks] = useState(true);
  const [query, setQuery] = useState("");
  const abortRef = useRef<AbortController | null>(null);

  const loadChoices = useCallback(async () => {
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setLoading(true);
    try {
      const res = await session.filterChoices(column, controller.signal);
      if (controller.signal.aborted || !res) return;
      setChoices(res);
      setSelected(
        new Set(res.items.filter((i) => i.checked).map((i) => i.value)),
      );
      setIncludeBlanks(res.blanksChecked);
    } catch {
      // Ignore abort / stale head errors; grid reload handles them.
    } finally {
      if (!controller.signal.aborted) setLoading(false);
    }
  }, [session, column]);

  useEffect(() => {
    if (opened) {
      setQuery("");
      void loadChoices();
    } else {
      abortRef.current?.abort();
    }
    return () => abortRef.current?.abort();
  }, [opened, loadChoices]);

  // Close reliably on Escape even when trigger pointerdown preserved grid focus
  // or choices are still loading (Mantine Popover only catches Escape inside its dropdown).
  useEffect(() => {
    if (!opened) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setOpened(false);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [opened]);

  const sheet = session.view?.sheet;
  if (!sheet?.autoFilter) return null;
  const af = sheet.autoFilter;
  const label = t["com.myoxus.workbook.filter-column-label"]({
    column: columnName(column),
  });

  const visibleItems = (choices?.items ?? []).filter((item) =>
    query.trim()
      ? item.value.toLowerCase().includes(query.trim().toLowerCase())
      : true,
  );

  const applyFilter = () => {
    if (!choices) return;
    const allSelected =
      choices.items.every((i) => selected.has(i.value)) &&
      (!choices.hasBlanks || includeBlanks);
    if (allSelected) {
      session.edit.autoFilter({
        clearColumn: { sheetId: sheet.id, column },
      });
    } else {
      session.edit.autoFilter({
        filterValues: {
          sheetId: sheet.id,
          column,
          values: Array.from(selected),
          includeBlanks,
        },
      });
    }
    setOpened(false);
  };

  return (
    <Popover
      opened={opened}
      onChange={setOpened}
      position="bottom-start"
      withinPortal
      clickOutsideCapture
      clickOutsideEvents={["pointerdown", "mousedown"]}
      closeOnEscape
      trapFocus
    >
      <PopoverTarget>
        <button
          type="button"
          className="workbook-filter-trigger"
          data-active={active ? "true" : undefined}
          data-testid={`workbook-filter-col-${column}`}
          aria-label={label}
          title={label}
          onPointerDown={(e) => {
            e.stopPropagation();
            e.preventDefault();
          }}
          onClick={(e) => {
            e.stopPropagation();
            setOpened((v) => !v);
          }}
        >
          {active ? <FilteredIcon /> : <ChevronDownIcon />}
        </button>
      </PopoverTarget>
      <PopoverContent
        onPointerDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Escape") setOpened(false);
        }}
        style={{ width: "15.625rem", padding: "0.5rem" }}
      >
        <Stack gap="xs">
          <Group gap="xs" grow>
            <Button
              variant="plain"
              size="small"
              prefix={<SortUpIcon />}
              onClick={() => {
                session.edit.sort([{ column, descending: false }], {
                  target: {
                    row: af.row,
                    column: af.column,
                    rows: af.rows,
                    columns: af.columns,
                  },
                  hasHeader: true,
                  autoExpand: false,
                });
                setOpened(false);
              }}
            >
              {t["com.myoxus.common.sort.title-asc"]()}
            </Button>
            <Button
              variant="plain"
              size="small"
              prefix={<SortDownIcon />}
              onClick={() => {
                session.edit.sort([{ column, descending: true }], {
                  target: {
                    row: af.row,
                    column: af.column,
                    rows: af.rows,
                    columns: af.columns,
                  },
                  hasHeader: true,
                  autoExpand: false,
                });
                setOpened(false);
              }}
            >
              {t["com.myoxus.common.sort.title-desc"]()}
            </Button>
          </Group>
          <Divider />
          <MyoxusTextInput
            data-autofocus
            value={query}
            onChange={setQuery}
            placeholder={t["com.myoxus.common.search"]()}
            aria-label={t["com.myoxus.common.search"]()}
          />
          {loading ? (
            <Group justify="center" py="sm">
              <Loading size={18} />
            </Group>
          ) : (
            <>
              <Group justify="space-between">
                <Button
                  variant="plain"
                  size="small"
                  onClick={() => {
                    setSelected(
                      new Set((choices?.items ?? []).map((i) => i.value)),
                    );
                    setIncludeBlanks(true);
                  }}
                >
                  {t["com.myoxus.keyboardShortcuts.selectAll"]()}
                </Button>
                <Button
                  variant="plain"
                  size="small"
                  onClick={() => {
                    setSelected(new Set());
                    setIncludeBlanks(false);
                  }}
                >
                  {t["com.myoxus.editor.field.clear"]()}
                </Button>
              </Group>
              <div className="workbook-filter-list">
                {visibleItems.map((item) => (
                  <Group
                    key={item.value}
                    justify="space-between"
                    wrap="nowrap"
                    py={2}
                  >
                    <Checkbox
                      size="sm"
                      checked={selected.has(item.value)}
                      label={item.value}
                      onChange={(_, checked) =>
                        setSelected((prev) => {
                          const next = new Set(prev);
                          if (checked) next.add(item.value);
                          else next.delete(item.value);
                          return next;
                        })
                      }
                    />
                    <MyoxusText tone="secondary" typographySlot="body-small">
                      {item.count}
                    </MyoxusText>
                  </Group>
                ))}
                {choices?.hasBlanks && (
                  <Checkbox
                    size="sm"
                    checked={includeBlanks}
                    label={t["com.myoxus.workbook.filter-blanks"]()}
                    onChange={(_, checked) => setIncludeBlanks(checked)}
                  />
                )}
              </div>
            </>
          )}
          <Divider />
          <Group justify="space-between">
            {active ? (
              <Button
                variant="plain"
                size="small"
                onClick={() => {
                  session.edit.autoFilter({
                    clearColumn: { sheetId: sheet.id, column },
                  });
                  setOpened(false);
                }}
              >
                {t["com.myoxus.workbook.filter-clear-column"]()}
              </Button>
            ) : (
              <span />
            )}
            <Button
              variant="primary"
              size="small"
              data-testid="workbook-filter-apply"
              disabled={loading || !choices}
              onClick={applyFilter}
            >
              {t["Apply"]()}
            </Button>
          </Group>
        </Stack>
      </PopoverContent>
    </Popover>
  );
}

// ---------------------------------------------------------------------------
// 6. Docked Find & Replace Bar
// ---------------------------------------------------------------------------

export function FindReplaceBar({
  session,
  showReplace,
  onToggleReplace,
  onClose,
}: {
  session: WorkbookSession;
  showReplace: boolean;
  onToggleReplace: () => void;
  onClose: () => void;
}) {
  const t = useI18n();
  const [query, setQuery] = useState("");
  const [replacement, setReplacement] = useState("");
  const [matchCase, setMatchCase] = useState(false);
  const [wholeCell, setWholeCell] = useState(false);
  const [lookInFormulas, setLookInFormulas] = useState(false);
  const [allSheets, setAllSheets] = useState(false);
  const [matches, setMatches] = useState<readonly FindMatch[]>([]);
  const [totalCount, setTotalCount] = useState(0);
  const [index, setIndex] = useState(0);
  const [searching, setSearching] = useState(false);
  const abortRef = useRef<AbortController | null>(null);
  const revisionId = session.info?.revisionId;
  const activeSheetId = session.view?.sheet.id;

  const jumpTo = useCallback(
    (match: FindMatch) => {
      if (session.view?.sheet.id !== match.sheetId) {
        session.switchSheet(match.sheetId);
      }
      void session.jump(match.address);
    },
    [session],
  );

  const runSearch = useCallback(
    async (autoJump: boolean) => {
      abortRef.current?.abort();
      const trimmed = query;
      if (!trimmed) {
        setMatches([]);
        setTotalCount(0);
        setIndex(0);
        return;
      }
      const controller = new AbortController();
      abortRef.current = controller;
      setSearching(true);
      try {
        const res = await session.find(
          {
            sheetId: allSheets ? null : (activeSheetId ?? null),
            query: trimmed,
            matchCase,
            wholeCell,
            lookInFormulas,
            limit: 200,
          },
          controller.signal,
        );
        if (controller.signal.aborted || !res) return;
        setMatches(res.matches);
        setTotalCount(res.totalCount);
        setIndex(0);
        if (autoJump && res.matches.length > 0) {
          jumpTo(res.matches[0]);
        }
      } catch {
        // Ignore aborted or stale revision search errors.
      } finally {
        if (!controller.signal.aborted) setSearching(false);
      }
    },
    [
      session,
      query,
      allSheets,
      activeSheetId,
      matchCase,
      wholeCell,
      lookInFormulas,
      jumpTo,
    ],
  );

  useEffect(() => {
    const timer = window.setTimeout(() => {
      void runSearch(false);
    }, 150);
    return () => {
      clearTimeout(timer);
      abortRef.current?.abort();
    };
  }, [runSearch, revisionId]);

  const step = (delta: -1 | 1) => {
    if (!matches.length) return;
    const next = (index + delta + matches.length) % matches.length;
    setIndex(next);
    jumpTo(matches[next]);
  };

  const canReplace =
    session.edit.enabled &&
    !session.edit.pending &&
    !session.stale &&
    query.length > 0 &&
    matches.length > 0;

  const replaceCurrent = () => {
    const current = matches[index];
    if (!current || !canReplace) return;
    session.edit.replace({
      sheetId: current.sheetId,
      target: {
        sheetId: current.sheetId,
        row: current.row,
        column: current.column,
        rows: 1,
        columns: 1,
      },
      find: query,
      replace: replacement,
      matchCase,
      wholeCell,
      replaceAll: false,
    });
  };

  const replaceAll = () => {
    if (!canReplace) return;
    session.edit.replace({
      sheetId: allSheets ? null : (activeSheetId ?? null),
      target: null,
      find: query,
      replace: replacement,
      matchCase,
      wholeCell,
      replaceAll: true,
    });
  };

  return (
    <Stack
      gap={0}
      className="workbook-find-bar"
      data-testid="workbook-find-bar"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <ToolbarSurface justify="flex-start" className="workbook-find-row">
        <MyoxusTextInput
          data-autofocus
          data-testid="workbook-find-input"
          preFix={<SearchIcon />}
          aria-label={t["com.myoxus.find-replace.find-placeholder"]()}
          placeholder={t["com.myoxus.find-replace.find-placeholder"]()}
          value={query}
          onChange={setQuery}
          onEnter={() => {
            if (matches.length > 0) step(1);
            else void runSearch(true);
          }}
          w="15rem"
        />
        <MyoxusText
          tone="secondary"
          typographySlot="body-small"
          data-testid="workbook-find-status"
          px="xs"
        >
          {searching && totalCount === 0
            ? "…"
            : query && totalCount === 0
              ? t["com.myoxus.find-replace.matches.no-matches"]()
              : totalCount > 0
                ? t["com.myoxus.workbook.find-count"]({
                    current: String(index + 1),
                    total: String(totalCount),
                  })
                : ""}
        </MyoxusText>
        <IconButton
          variant="plain"
          data-testid="workbook-find-prev"
          aria-label={t["com.myoxus.find-replace.previous-match"]()}
          tooltip={t["com.myoxus.find-replace.previous-match"]()}
          disabled={matches.length === 0}
          onClick={() => step(-1)}
        >
          <ChevronUpIcon />
        </IconButton>
        <IconButton
          variant="plain"
          data-testid="workbook-find-next"
          aria-label={t["com.myoxus.find-replace.next-match"]()}
          tooltip={t["com.myoxus.find-replace.next-match"]()}
          disabled={matches.length === 0}
          onClick={() => step(1)}
        >
          <ChevronDownIcon />
        </IconButton>
        <Divider orientation="vertical" />
        <IconButton
          variant={matchCase ? "solid" : "plain"}
          data-testid="workbook-find-case"
          aria-label={t["com.myoxus.find-replace.option.match-case"]()}
          aria-pressed={matchCase}
          tooltip={t["com.myoxus.find-replace.option.match-case"]()}
          onClick={() => setMatchCase((v) => !v)}
        >
          <span className="workbook-glyph-btn" aria-hidden="true">
            Aa
          </span>
        </IconButton>
        <IconButton
          variant={wholeCell ? "solid" : "plain"}
          data-testid="workbook-find-whole"
          aria-label={t["com.myoxus.workbook.find-whole-cell"]()}
          aria-pressed={wholeCell}
          tooltip={t["com.myoxus.workbook.find-whole-cell"]()}
          onClick={() => setWholeCell((v) => !v)}
        >
          <span className="workbook-glyph-btn" aria-hidden="true">
            =
          </span>
        </IconButton>
        <IconButton
          variant={lookInFormulas ? "solid" : "plain"}
          data-testid="workbook-find-formulas"
          aria-label={t["com.myoxus.workbook.find-in-formulas"]()}
          aria-pressed={lookInFormulas}
          tooltip={t["com.myoxus.workbook.find-in-formulas"]()}
          onClick={() => setLookInFormulas((v) => !v)}
        >
          <span className="workbook-glyph-btn" aria-hidden="true">
            fx
          </span>
        </IconButton>
        {(session.info?.sheets.length ?? 0) > 1 && (
          <Button
            variant={allSheets ? "secondary" : "plain"}
            size="small"
            data-testid="workbook-find-scope"
            onClick={() => setAllSheets((v) => !v)}
          >
            {allSheets
              ? t["com.myoxus.workbook.find-scope-workbook"]()
              : t["com.myoxus.workbook.find-scope-sheet"]()}
          </Button>
        )}
        <Divider orientation="vertical" />
        {session.edit.enabled && (
          <IconButton
            variant={showReplace ? "soft" : "plain"}
            data-testid="workbook-toggle-replace"
            aria-label={t["com.myoxus.find-replace.toggle-replace"]()}
            aria-pressed={showReplace}
            tooltip={t["com.myoxus.find-replace.toggle-replace"]()}
            onClick={onToggleReplace}
          >
            <ReplaceIcon />
          </IconButton>
        )}
        <IconButton
          variant="plain"
          data-testid="workbook-find-close"
          aria-label={t["com.myoxus.peek-view-controls.close"]()}
          tooltip={t["com.myoxus.peek-view-controls.close"]()}
          onClick={onClose}
        >
          <CloseIcon />
        </IconButton>
      </ToolbarSurface>
      {showReplace && session.edit.enabled && (
        <ToolbarSurface justify="flex-start" className="workbook-find-row">
          <MyoxusTextInput
            data-testid="workbook-replace-input"
            preFix={<ReplaceIcon />}
            aria-label={t["com.myoxus.find-replace.replace-placeholder"]()}
            placeholder={t["com.myoxus.find-replace.replace-placeholder"]()}
            value={replacement}
            onChange={setReplacement}
            onEnter={replaceCurrent}
            w="15rem"
          />
          <Button
            variant="plain"
            size="small"
            data-testid="workbook-replace-one"
            disabled={!canReplace}
            onClick={replaceCurrent}
          >
            {t["com.myoxus.find-replace.replace"]()}
          </Button>
          <Button
            variant="primary"
            size="small"
            data-testid="workbook-replace-all"
            disabled={!canReplace}
            onClick={replaceAll}
          >
            {t["com.myoxus.find-replace.replace-all"]()}
          </Button>
        </ToolbarSurface>
      )}
    </Stack>
  );
}
