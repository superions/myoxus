// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import {
  BoldIcon,
  BrushIcon,
  ClipboardCheckIcon,
  CopyIcon,
  EraserIcon,
  FilterIcon,
  FilterUndoIcon,
  FontIcon,
  GridIcon,
  GroupingIcon,
  HeaderRowIcon,
  InsertBelowIcon,
  InsertRightIcon,
  ItalicIcon,
  MathPanelIcon,
  MinusIcon,
  PasteIcon,
  PinIcon,
  SortDownIcon,
  SortUpIcon,
  StrikeThroughIcon,
  UnderLineIcon,
  UnpinIcon,
  WrapIcon,
} from "@myoxus/icons/react";
import {
  MenuItem,
  MenuSeparator,
  MenuSub,
  MyoxusText,
} from "@myoxus/ui-facade";
import {
  addressName,
  type BorderPreset,
  type NumberPreset,
  type SheetAxis,
  type WorkbookSession,
} from "@virgultum/content/workbook";
import { readCells, writeCells } from "./clipboard";
import { LineItems } from "./structure";

export interface EmbeddedContextActions {
  canAddRow: boolean;
  canAddColumn: boolean;
  canRemoveRow: boolean;
  canRemoveColumn: boolean;
  onAddRow: () => void;
  onAddColumn: () => void;
  onRemoveRow: () => void;
  onRemoveColumn: () => void;
  gridlines: boolean;
  headers: boolean;
  onToggleGridlines: () => void;
  onToggleHeaders: () => void;
}

/** Excel / GridCraft right-click menu shared by full Spreadsheets and embedded Calculation tables. */
export function GridContextMenu({
  session,
  axis,
  embeddedActions,
}: {
  session: WorkbookSession;
  axis?: SheetAxis;
  embeddedActions?: EmbeddedContextActions;
}) {
  const t = useI18n();
  const { info, view, edit, selection } = session;
  if (!info || !view) return null;

  const isEmbedded = Boolean(view.bounds || info.calcTable);
  const canEdit =
    edit.enabled && !edit.pending && !session.stale && !session.error;
  const canCopy = edit.clipboard.enabled && !edit.clipboard.busy;
  const canFormat = canEdit && !edit.formatting.disabled;
  const state = edit.formatting;
  const canSum = Boolean(
    canEdit &&
    !axis &&
    info.language?.functions.some((f) => f.canonical === "SUM"),
  );
  const sheet = view.sheet;
  const active = view.active;
  const isFrozen = sheet.frozenRows > 0 || sheet.frozenColumns > 0;
  const hasAutoFilter = Boolean(sheet.autoFilter);
  const hasActiveFilterCriteria = Boolean(
    sheet.autoFilter && sheet.autoFilter.filteredColumns.length > 0,
  );

  const numberPresets: readonly [NumberPreset, string][] = [
    ["GENERAL", t["com.myoxus.workbook.general"]()],
    ["NUMBER", t["com.myoxus.workbook.number"]()],
    ["COMMA", t["com.myoxus.workbook.comma"]()],
    ["EURO", "EUR · €"],
    ["PERCENTAGE", t["com.myoxus.workbook.percentage"]()],
    ["DATE", t["Date"]()],
  ];

  const borderPresets: readonly [BorderPreset, string][] = [
    ["ALL", t["com.myoxus.workbook.border-all"]()],
    ["OUTSIDE", t["com.myoxus.workbook.border-outside"]()],
    ["BOTTOM_DOUBLE", t["com.myoxus.workbook.border-bottom-double"]()],
    ["NONE", t["com.myoxus.workbook.border-none"]()],
  ];

  // For embedded tables, sorting stays strictly inside the bound Calc Table area.
  const embeddedSortTarget =
    selection.rows > 1 ? selection : (view.bounds ?? selection);
  const canSortEmbedded = isEmbedded && canEdit && embeddedSortTarget.rows > 1;
  const canSortFull = !isEmbedded && canEdit && axis !== "ROWS";

  const sortColumn = Math.max(
    embeddedSortTarget.column,
    Math.min(
      active.column,
      embeddedSortTarget.column + embeddedSortTarget.columns - 1,
    ),
  );

  const freezeRows = axis === "COLUMNS" ? 0 : active.row;
  const freezeCols = axis === "ROWS" ? 0 : active.column;
  const canFreezeAtSelection =
    !isEmbedded && canEdit && (freezeRows > 0 || freezeCols > 0);

  const shortcutMod =
    typeof navigator !== "undefined" &&
    /Mac|iPhone|iPad/i.test(navigator.platform || navigator.userAgent)
      ? "⌘"
      : "Ctrl+";
  const shortcutHint = (keys: string) => (
    <MyoxusText
      component="span"
      ms="md"
      tone="secondary"
      typographySlot="caption"
    >
      {keys}
    </MyoxusText>
  );

  return (
    <>
      {canCopy && (
        <MenuItem
          data-testid="workbook-ctx-copy"
          prefix={<CopyIcon />}
          suffix={shortcutHint(`${shortcutMod}C`)}
          onSelect={() => void edit.clipboard.copy(writeCells)}
        >
          {t["Copy"]()}
        </MenuItem>
      )}
      {canEdit && edit.clipboard.enabled && (
        <>
          <MenuItem
            data-testid="workbook-ctx-paste"
            prefix={<PasteIcon />}
            suffix={shortcutHint(`${shortcutMod}V`)}
            disabled={edit.clipboard.busy}
            onSelect={() => void edit.clipboard.paste(readCells)}
          >
            {t["com.myoxus.context-menu.paste"]()}
          </MenuItem>
          <MenuItem
            data-testid="workbook-ctx-paste-values"
            prefix={<ClipboardCheckIcon />}
            suffix={shortcutHint(shortcutMod === "⌘" ? "⌘⇧V" : "Ctrl+Shift+V")}
            disabled={edit.clipboard.busy}
            onSelect={() => void edit.clipboard.paste(readCells, true)}
          >
            {t["com.myoxus.workbook.paste-values"]()}
          </MenuItem>
        </>
      )}
      {canFormat && !axis && (
        <MenuItem
          data-testid="workbook-ctx-format-painter"
          prefix={<BrushIcon />}
          checked={Boolean(edit.formatPainter)}
          onSelect={() => edit.pickFormatPainter(false)}
        >
          {t["com.myoxus.workbook.format-painter"]()}
        </MenuItem>
      )}

      {canEdit && (
        <>
          <MenuSeparator />
          <MenuItem
            data-testid="workbook-ctx-clear"
            prefix={<EraserIcon />}
            onSelect={() => edit.clear()}
          >
            {t["com.myoxus.workbook.clear"]()}
          </MenuItem>
          {canSum && (
            <MenuItem
              data-testid="workbook-ctx-autosum"
              prefix={<MathPanelIcon />}
              onSelect={() => void edit.formula.sum()}
            >
              {t["com.myoxus.workbook.sum"]()}
            </MenuItem>
          )}
        </>
      )}

      {canFormat && (
        <>
          <MenuSeparator />
          <MenuSub
            triggerOptions={{
              prefix: <FontIcon />,
              "data-testid": "workbook-ctx-format",
            }}
            items={
              <>
                <MenuItem
                  prefix={<BoldIcon />}
                  checked={state.bold === true}
                  onSelect={() => edit.toggle("bold")}
                >
                  {t["Bold"]()}
                </MenuItem>
                <MenuItem
                  prefix={<ItalicIcon />}
                  checked={state.italic === true}
                  onSelect={() => edit.toggle("italic")}
                >
                  {t["com.myoxus.keyboardShortcuts.italic"]()}
                </MenuItem>
                <MenuItem
                  prefix={<UnderLineIcon />}
                  checked={state.underline === true}
                  onSelect={() => edit.toggle("underline")}
                >
                  {t["com.myoxus.keyboardShortcuts.underline"]()}
                </MenuItem>
                <MenuItem
                  prefix={<StrikeThroughIcon />}
                  checked={state.strike === true}
                  onSelect={() => edit.toggle("strike")}
                >
                  {t["com.myoxus.keyboardShortcuts.strikethrough"]()}
                </MenuItem>
                <MenuItem
                  prefix={<WrapIcon />}
                  checked={state.wrap === true}
                  onSelect={() => edit.toggle("wrap")}
                >
                  {t["com.myoxus.workbook.wrap-text"]()}
                </MenuItem>
                <MenuSeparator />
                {numberPresets.map(([preset, label]) => (
                  <MenuItem
                    key={preset}
                    checked={state.number === preset}
                    onSelect={() => edit.format({ number: preset })}
                  >
                    {label}
                  </MenuItem>
                ))}
                <MenuSeparator />
                {borderPresets.map(([preset, label]) => (
                  <MenuItem
                    key={preset}
                    onSelect={() => edit.format({ border: preset })}
                  >
                    {label}
                  </MenuItem>
                ))}
              </>
            }
          >
            {t["com.myoxus.workbook.format"]()}
          </MenuSub>
          {!axis && state.canMerge && (
            <MenuItem
              data-testid="workbook-ctx-merge"
              prefix={<GroupingIcon />}
              onSelect={() => edit.merge("MERGE_CENTER")}
            >
              {t["com.myoxus.workbook.merge-center"]()}
            </MenuItem>
          )}
          {!axis && state.merged && (
            <MenuItem
              data-testid="workbook-ctx-unmerge"
              prefix={<GroupingIcon />}
              onSelect={() => edit.merge("UNMERGE")}
            >
              {t["com.myoxus.workbook.unmerge-cells"]()}
            </MenuItem>
          )}
        </>
      )}

      {(canSortFull || canSortEmbedded) && (
        <>
          <MenuSeparator />
          <MenuItem
            data-testid="workbook-ctx-sort-asc"
            prefix={<SortUpIcon />}
            onSelect={() =>
              isEmbedded
                ? edit.sort([{ column: sortColumn, descending: false }], {
                    target: embeddedSortTarget,
                    autoExpand: false,
                  })
                : edit.sort([{ column: active.column, descending: false }], {
                    autoExpand: true,
                  })
            }
          >
            {t["com.myoxus.workbook.sort-asc"]()}
          </MenuItem>
          <MenuItem
            data-testid="workbook-ctx-sort-desc"
            prefix={<SortDownIcon />}
            onSelect={() =>
              isEmbedded
                ? edit.sort([{ column: sortColumn, descending: true }], {
                    target: embeddedSortTarget,
                    autoExpand: false,
                  })
                : edit.sort([{ column: active.column, descending: true }], {
                    autoExpand: true,
                  })
            }
          >
            {t["com.myoxus.workbook.sort-desc"]()}
          </MenuItem>
          {!isEmbedded && (
            <MenuItem
              data-testid="workbook-ctx-filter"
              prefix={<FilterIcon />}
              checked={hasAutoFilter}
              onSelect={() =>
                edit.autoFilter({
                  toggle: { sheetId: sheet.id, ...selection },
                })
              }
            >
              {t["com.myoxus.workbook.filter-toggle"]()}
            </MenuItem>
          )}
          {!isEmbedded && hasActiveFilterCriteria && (
            <MenuItem
              prefix={<FilterUndoIcon />}
              onSelect={() => edit.autoFilter({ clearAll: sheet.id })}
            >
              {t["com.myoxus.workbook.filter-clear-all"]()}
            </MenuItem>
          )}
        </>
      )}

      {!isEmbedded && edit.structure.enabled && (
        <>
          <MenuSeparator />
          <LineItems session={session} axis={axis} />
        </>
      )}

      {!isEmbedded && (canFreezeAtSelection || isFrozen) && (
        <>
          <MenuSeparator />
          {canFreezeAtSelection && (
            <MenuItem
              data-testid="workbook-ctx-freeze"
              prefix={<PinIcon />}
              onSelect={() => edit.freeze(freezeRows, freezeCols)}
            >
              {t["com.myoxus.workbook.freeze-at-cell"]({
                cell: addressName({ row: freezeRows, column: freezeCols }),
              })}
            </MenuItem>
          )}
          {isFrozen && (
            <MenuItem
              data-testid="workbook-ctx-unfreeze"
              prefix={<UnpinIcon />}
              onSelect={() => edit.freeze(0, 0)}
            >
              {t["com.myoxus.workbook.unfreeze-panes"]()}
            </MenuItem>
          )}
        </>
      )}

      {embeddedActions && (
        <>
          <MenuSeparator />
          {embeddedActions.canAddRow && (
            <MenuItem
              data-testid="workbook-ctx-add-row"
              prefix={<InsertBelowIcon />}
              onSelect={embeddedActions.onAddRow}
            >
              {t["com.myoxus.calc-table.add-row"]()}
            </MenuItem>
          )}
          {embeddedActions.canAddColumn && (
            <MenuItem
              data-testid="workbook-ctx-add-column"
              prefix={<InsertRightIcon />}
              onSelect={embeddedActions.onAddColumn}
            >
              {t["com.myoxus.calc-table.add-column"]()}
            </MenuItem>
          )}
          {embeddedActions.canRemoveRow && (
            <MenuItem
              prefix={<MinusIcon />}
              onSelect={embeddedActions.onRemoveRow}
            >
              {t["com.myoxus.calc-table.remove-row"]()}
            </MenuItem>
          )}
          {embeddedActions.canRemoveColumn && (
            <MenuItem
              prefix={<MinusIcon />}
              onSelect={embeddedActions.onRemoveColumn}
            >
              {t["com.myoxus.calc-table.remove-column"]()}
            </MenuItem>
          )}
          <MenuSeparator />
          <MenuItem
            prefix={<GridIcon />}
            checked={embeddedActions.gridlines}
            onSelect={embeddedActions.onToggleGridlines}
          >
            {t["com.myoxus.workbook.gridlines"]()}
          </MenuItem>
          <MenuItem
            prefix={<HeaderRowIcon />}
            checked={embeddedActions.headers}
            onSelect={embeddedActions.onToggleHeaders}
          >
            {t["com.myoxus.workbook.headers"]()}
          </MenuItem>
        </>
      )}
    </>
  );
}
