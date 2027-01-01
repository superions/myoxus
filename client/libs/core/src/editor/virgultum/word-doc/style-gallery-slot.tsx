// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { ViewService, WorkbenchService } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { PaletteIcon } from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import {
  Button,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MenuScrollableSection,
  MenuSectionLabel,
  MenuSeparator,
  Stack,
  ToolbarRibbonGroup,
  ToolbarRibbonSelect,
} from "@myoxus/ui-facade";
import {
  formatParagraphRange,
  getParagraphDelta,
  getParagraphYText,
  getStoryBlock,
  isCollapsedWordSelection,
  listOrderedStoryBlocks,
  resolveWordTextColorCss,
  setParagraphMark,
  toPlainObject,
  type WordDocSession,
  type WordDocTableCellsSelection,
} from "@virgultum/content/word-doc";
import {
  applyStyleToParagraph,
  createCustomStyle,
  getWordDocStyleSheet,
  listGalleryStyles,
  resolveEffectiveCharProps,
  type WordDocCreateStyleInput,
  type WordDocStyle,
  type WordDocStyleSheet,
} from "@virgultum/content/word-doc/styles-ops";
import {
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import * as Y from "yjs";

import {
  applyWordCharPatch,
  clearPendingTypingMarks,
  getPendingTypingMarks,
  getResolvedTypingAttrsAt,
  inspectActiveWordFormatting,
  resolveWordSelection,
  subscribePendingTypingMarks,
} from "./selection-ops";

export interface WordDocStyleGallerySlotProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly onOpenStylesInspector?: () => void;
}

/**
 * Standard WordCraft built-in quick presets materialized lazily if a minimal
 * imported document omitted them from `meta.styles`.
 */
const STANDARD_STYLE_PRESETS: readonly WordDocCreateStyleInput[] = [
  {
    id: "Normal",
    name: "Normal",
    kind: "paragraph",
    priority: 1,
    quick: true,
    default: true,
    para: { spaceAfter: 8 },
    chr: { size: 11 },
  },
  {
    id: "Heading1",
    name: "Heading 1",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 9,
    quick: true,
    para: { spaceBefore: 12, spaceAfter: 4, keepNext: true, outlineLevel: 0 },
    chr: { size: 20, bold: true },
  },
  {
    id: "Heading2",
    name: "Heading 2",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 10,
    quick: true,
    para: { spaceBefore: 10, spaceAfter: 4, keepNext: true, outlineLevel: 1 },
    chr: { size: 16, bold: true },
  },
  {
    id: "Heading3",
    name: "Heading 3",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 11,
    quick: true,
    para: { spaceBefore: 8, spaceAfter: 4, keepNext: true, outlineLevel: 2 },
    chr: { size: 14, bold: true },
  },
  {
    id: "Heading4",
    name: "Heading 4",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 12,
    quick: true,
    para: { spaceBefore: 6, spaceAfter: 2, keepNext: true, outlineLevel: 3 },
    chr: { size: 12, bold: true, italic: true },
  },
  {
    id: "Heading5",
    name: "Heading 5",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 13,
    quick: true,
    para: { spaceBefore: 4, spaceAfter: 2, keepNext: true, outlineLevel: 4 },
    chr: { size: 11, bold: true },
  },
  {
    id: "Heading6",
    name: "Heading 6",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 14,
    quick: true,
    para: { spaceBefore: 4, spaceAfter: 2, keepNext: true, outlineLevel: 5 },
    chr: { size: 11, italic: true },
  },
  {
    id: "Heading7",
    name: "Heading 7",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 15,
    quick: false,
    para: { spaceBefore: 4, spaceAfter: 2, keepNext: true, outlineLevel: 6 },
    chr: { size: 11, italic: true },
  },
  {
    id: "Heading8",
    name: "Heading 8",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 16,
    quick: false,
    para: { spaceBefore: 4, spaceAfter: 2, keepNext: true, outlineLevel: 7 },
    chr: { size: 10.5 },
  },
  {
    id: "Heading9",
    name: "Heading 9",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 17,
    quick: false,
    para: { spaceBefore: 4, spaceAfter: 2, keepNext: true, outlineLevel: 8 },
    chr: { size: 10.5, italic: true },
  },
  {
    id: "Title",
    name: "Title",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 10,
    quick: true,
    para: { spaceAfter: 6 },
    chr: { size: 28, bold: true },
  },
  {
    id: "Subtitle",
    name: "Subtitle",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 11,
    quick: true,
    para: { spaceAfter: 8 },
    chr: { size: 15, italic: true },
  },
  {
    id: "Quote",
    name: "Quote",
    kind: "paragraph",
    basedOn: "Normal",
    next: "Normal",
    priority: 29,
    quick: true,
    para: { indentLeft: 36, indentRight: 36, spaceBefore: 8, spaceAfter: 8 },
    chr: { italic: true },
  },
];

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function restoreActiveStoryFocus(
  activeStoryId: string,
  anchorEl: HTMLElement | null,
) {
  if (typeof document === "undefined") return;
  requestAnimationFrame(() => {
    const scope: ParentNode =
      anchorEl?.closest(".word-doc-workspace") ?? document;
    const escapedId =
      typeof CSS !== "undefined" && typeof CSS.escape === "function"
        ? CSS.escape(activeStoryId)
        : activeStoryId.replace(/["\\]/g, "\\$&");
    const targeted = scope.querySelector<HTMLElement>(
      `[data-word-story-root="${escapedId}"][contenteditable="true"]`,
    );
    const editable =
      targeted ??
      scope.querySelector<HTMLElement>(
        '.word-doc-story-root[contenteditable="true"]',
      );
    editable?.focus({ preventScroll: true });
  });
}

function listSelectedTableCellParagraphs(
  ydoc: Y.Doc,
  selection: WordDocTableCellsSelection,
): Array<{ storyId: string; blockId: string }> {
  const tableBlock = getStoryBlock(
    ydoc,
    selection.storyId,
    selection.tableBlockId,
  );
  if (!tableBlock || tableBlock.kind !== "table") return [];
  const gridColsMap = tableBlock.map.get("gridCols");
  const rowsMap = tableBlock.map.get("rows");
  const cellsMap = tableBlock.map.get("cells");
  if (
    !(gridColsMap instanceof Y.Map) ||
    !(rowsMap instanceof Y.Map) ||
    !(cellsMap instanceof Y.Map)
  ) {
    return [];
  }

  const orderedCols: string[] = [];
  gridColsMap.forEach((raw, id) => {
    if (typeof toPlainObject(raw)?.order === "string") orderedCols.push(id);
  });
  orderedCols.sort((a, b) => {
    const oa = String(toPlainObject(gridColsMap.get(a))?.order ?? "");
    const ob = String(toPlainObject(gridColsMap.get(b))?.order ?? "");
    return oa === ob ? a.localeCompare(b) : oa < ob ? -1 : 1;
  });

  const orderedRows: string[] = [];
  rowsMap.forEach((raw, id) => {
    if (typeof toPlainObject(raw)?.order === "string") orderedRows.push(id);
  });
  orderedRows.sort((a, b) => {
    const oa = String(toPlainObject(rowsMap.get(a))?.order ?? "");
    const ob = String(toPlainObject(rowsMap.get(b))?.order ?? "");
    return oa === ob ? a.localeCompare(b) : oa < ob ? -1 : 1;
  });

  const r1 = orderedRows.indexOf(selection.startRowId);
  const r2 = orderedRows.indexOf(selection.endRowId);
  const c1 = orderedCols.indexOf(selection.startColId);
  const c2 = orderedCols.indexOf(selection.endColId);
  if (r1 === -1 || r2 === -1 || c1 === -1 || c2 === -1) return [];

  const rowSet = new Set(
    orderedRows.slice(Math.min(r1, r2), Math.max(r1, r2) + 1),
  );
  const colSet = new Set(
    orderedCols.slice(Math.min(c1, c2), Math.max(c1, c2) + 1),
  );
  const seenStories = new Set<string>();
  const targets: Array<{ storyId: string; blockId: string }> = [];

  cellsMap.forEach((rawCell) => {
    const cell = toPlainObject(rawCell);
    if (!cell) return;
    const rowId = typeof cell.rowId === "string" ? cell.rowId : "";
    const startCol = typeof cell.startColId === "string" ? cell.startColId : "";
    const endCol = typeof cell.endColId === "string" ? cell.endColId : startCol;
    const cellStoryId = typeof cell.storyId === "string" ? cell.storyId : "";
    if (!rowSet.has(rowId) || !cellStoryId || seenStories.has(cellStoryId)) {
      return;
    }
    const scIdx = orderedCols.indexOf(startCol);
    const ecIdx = orderedCols.indexOf(endCol);
    if (scIdx === -1 || ecIdx === -1) return;
    const overlaps = orderedCols
      .slice(Math.min(scIdx, ecIdx), Math.max(scIdx, ecIdx) + 1)
      .some((cid) => colSet.has(cid));
    if (!overlaps) return;

    seenStories.add(cellStoryId);
    for (const blk of listOrderedStoryBlocks(ydoc, cellStoryId)) {
      if (blk.kind === "para") {
        targets.push({ storyId: cellStoryId, blockId: blk.blockId });
      }
    }
  });
  return targets;
}

/**
 * Inspect the active direct character style ID (`CharProps.style`) at the
 * current caret, range selection, or pending typing marks.
 */
export function readActiveCharStyleId(
  session: WordDocSession,
  activeStoryId: string,
): string | null {
  const { storyId, paragraphs, startOffset, endOffset, isRange } =
    resolveWordSelection(session, activeStoryId);
  const first = paragraphs[0];
  if (!first) return null;

  if (isRange) {
    for (let idx = 0; idx < paragraphs.length; idx += 1) {
      const blk = paragraphs[idx]!;
      const delta = getParagraphDelta(session.ydoc, storyId, blk.blockId);
      const alignedLen = delta.reduce(
        (acc, op) =>
          acc + (typeof op.insert === "string" ? op.insert.length : 1),
        0,
      );
      const segStart = idx === 0 ? startOffset : 0;
      const segEnd = idx === paragraphs.length - 1 ? endOffset : alignedLen;
      if (segEnd <= segStart) continue;
      let pos = 0;
      for (const op of delta) {
        const len = typeof op.insert === "string" ? op.insert.length : 1;
        const opEnd = pos + len;
        if (typeof op.insert === "string" && opEnd > segStart && pos < segEnd) {
          const styleId = op.attributes?.style;
          return typeof styleId === "string" && styleId.trim()
            ? styleId.trim()
            : null;
        }
        pos = opEnd;
      }
    }
    return null;
  }

  const pending = getPendingTypingMarks(
    session,
    storyId,
    first.blockId,
    startOffset,
  );
  if (pending && "style" in pending) {
    const raw = pending.style;
    return typeof raw === "string" && raw.trim() ? raw.trim() : null;
  }
  const typingAttrs = getResolvedTypingAttrsAt(
    session,
    storyId,
    first.blockId,
    startOffset,
  );
  const styleId = typingAttrs?.style;
  return typeof styleId === "string" && styleId.trim() ? styleId.trim() : null;
}

/**
 * Apply a paragraph or character style to the active selection (including
 * `tableCells` selections) inside a single atomic CRDT transaction.
 */
export function applyWordStyleToSelection(
  session: WordDocSession,
  activeStoryId: string,
  style: Pick<WordDocStyle, "id" | "kind">,
): void {
  if (session.readonly) return;

  if (session.selection?.kind === "tableCells") {
    const targets = listSelectedTableCellParagraphs(
      session.ydoc,
      session.selection,
    );
    if (targets.length === 0) return;
    session.ydoc.transact(() => {
      for (const target of targets) {
        if (style.kind === "character") {
          const ytext = getParagraphYText(
            session.ydoc,
            target.storyId,
            target.blockId,
          );
          if (ytext && ytext.length > 0) {
            formatParagraphRange(
              session.ydoc,
              target.storyId,
              target.blockId,
              0,
              ytext.length,
              { style: style.id },
              session.localOrigin,
            );
          } else {
            setParagraphMark(
              session.ydoc,
              target.storyId,
              target.blockId,
              { style: style.id },
              session.localOrigin,
            );
          }
        } else {
          applyStyleToParagraph(
            session.ydoc,
            target.storyId,
            target.blockId,
            style.id,
            session.localOrigin,
          );
        }
      }
    }, session.localOrigin);
    clearPendingTypingMarks(session);
    return;
  }

  if (style.kind === "character") {
    applyWordCharPatch(session, activeStoryId, { style: style.id });
    return;
  }

  const resolved = resolveWordSelection(session, activeStoryId);
  if (resolved.paragraphs.length === 0) return;

  session.ydoc.transact(() => {
    for (const para of resolved.paragraphs) {
      applyStyleToParagraph(
        session.ydoc,
        resolved.storyId,
        para.blockId,
        style.id,
        session.localOrigin,
      );
    }
  }, session.localOrigin);

  if (
    !session.selection ||
    (session.selection.kind === "text" &&
      isCollapsedWordSelection(session.selection))
  ) {
    clearPendingTypingMarks(session);
  }
}

/**
 * Resolve preview inline styles (font weight, italic, underline, optional color
 * dot CSS color) for a style card while preserving legible semantic UI text
 * contrast in both Light and Dark themes.
 */
export function describeStylePreview(
  sheet: WordDocStyleSheet,
  style: WordDocStyle,
): {
  readonly textStyle: CSSProperties;
  readonly swatchCss: string | undefined;
} {
  const resolved = resolveEffectiveCharProps(
    sheet,
    style.kind === "paragraph" ? style.id : undefined,
    style.kind === "character" ? { style: style.id } : undefined,
  ).resolved;

  const textStyle: CSSProperties = {
    fontWeight: resolved.bold ? 700 : 400,
    fontStyle: resolved.italic ? "italic" : "normal",
    textDecoration:
      resolved.underline && resolved.underline !== "none"
        ? "underline"
        : undefined,
  };

  const swatchCss = resolveWordTextColorCss(resolved.color) ?? undefined;
  return { textStyle, swatchCss };
}

/**
 * Quick Style Gallery ribbon group (`WD-07b`): compact 2-row gallery showing
 * quick styles (`Normal`, `Heading 1–9`, `Title`, `Subtitle`, `Quote`, + custom
 * styles), an overflow menu for all styles, and an inspector trigger opening
 * the Right-Sidebar Styles Inspector (`surfaceId="styles"`).
 */
export function WordDocStyleGallerySlot({
  session,
  activeStoryId,
  readonly,
  onOpenStylesInspector,
}: WordDocStyleGallerySlotProps) {
  const t = useI18n();
  const viewService = useServiceOptional(ViewService);
  const workbenchService = useServiceOptional(WorkbenchService);
  const disabled = readonly || session.readonly;
  const [tick, setTick] = useState(0);
  const [menuOpen, setMenuOpen] = useState(false);
  const galleryRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const unsubSession = session.subscribe(() => setTick((v) => v + 1));
    const unsubMarks = subscribePendingTypingMarks(session, () =>
      setTick((v) => v + 1),
    );
    return () => {
      unsubSession();
      unsubMarks();
    };
  }, [session]);

  const { sheet, activeParaStyleId, activeCharStyleId } = useMemo(() => {
    void tick;
    const currentSheet = getWordDocStyleSheet(session.ydoc);
    const active = inspectActiveWordFormatting(session, activeStoryId);
    const resolved = resolveWordSelection(session, activeStoryId);
    const firstPara = resolved.paragraphs[0];
    const paraStyle = firstPara?.props?.style ?? active.para?.style ?? "Normal";
    return {
      sheet: currentSheet,
      activeParaStyleId: paraStyle,
      activeCharStyleId: readActiveCharStyleId(session, activeStoryId),
    };
  }, [activeStoryId, session, tick]);

  const galleryStyles = useMemo(() => {
    const quick = listGalleryStyles(sheet).filter(
      (s) => s.kind === "paragraph" || s.kind === "character",
    );
    if (quick.length > 0) return quick;
    return sheet.styles.filter(
      (s) => !s.hidden && (s.kind === "paragraph" || s.kind === "character"),
    );
  }, [sheet]);

  // Surface 5 quick style chips across two rows (3 + 2 beside More/Inspector)
  // so the Home ribbon fits cleanly at 1366x820 and always shows the active style.
  const ribbonCards = useMemo(() => {
    const visible = galleryStyles.slice(0, 5);
    const activeTargetId = activeCharStyleId ?? activeParaStyleId;
    if (activeTargetId && !visible.some((s) => s.id === activeTargetId)) {
      const activeEntry = sheet.styles.find(
        (s) =>
          s.id === activeTargetId &&
          (s.kind === "paragraph" || s.kind === "character"),
      );
      if (activeEntry && visible.length >= 5) {
        return [...visible.slice(0, 4), activeEntry];
      }
      if (activeEntry) {
        return [...visible, activeEntry];
      }
    }
    return visible;
  }, [activeCharStyleId, activeParaStyleId, galleryStyles, sheet.styles]);

  const allEditableStyles = useMemo(() => {
    return sheet.styles
      .filter(
        (s) => !s.hidden && (s.kind === "paragraph" || s.kind === "character"),
      )
      .sort((a, b) => {
        if (Boolean(a.quick) !== Boolean(b.quick)) {
          return a.quick ? -1 : 1;
        }
        const pa = a.priority ?? 99;
        const pb = b.priority ?? 99;
        if (pa !== pb) return pa - pb;
        return a.name.localeCompare(b.name);
      });
  }, [sheet.styles]);

  const missingStandardPresets = useMemo(() => {
    const existingIds = new Set(sheet.styles.map((s) => s.id.toLowerCase()));
    const existingNames = new Set(
      sheet.styles.map((s) => s.name.toLowerCase()),
    );
    return STANDARD_STYLE_PRESETS.filter(
      (preset) =>
        !existingIds.has((preset.id ?? "").toLowerCase()) &&
        !existingNames.has(preset.name.toLowerCase()),
    );
  }, [sheet.styles]);

  const handleApplyExisting = useCallback(
    (style: WordDocStyle, fromMenu = false) => {
      if (disabled) return;
      applyWordStyleToSelection(session, activeStoryId, style);
      if (fromMenu) {
        setMenuOpen(false);
        restoreActiveStoryFocus(activeStoryId, galleryRef.current);
      }
    },
    [activeStoryId, disabled, session],
  );

  const handleApplyPreset = useCallback(
    (preset: WordDocCreateStyleInput) => {
      if (disabled) return;
      let created: WordDocStyle | null = null;
      session.ydoc.transact(() => {
        const current = getWordDocStyleSheet(session.ydoc);
        const existing = current.styles.find(
          (s) =>
            s.id === preset.id ||
            s.name.toLowerCase() === preset.name.toLowerCase(),
        );
        if (existing) {
          created = existing;
        } else {
          const baseAvailable =
            preset.basedOn &&
            current.styles.some((s) => s.id === preset.basedOn)
              ? preset.basedOn
              : null;
          const nextAvailable =
            preset.next && current.styles.some((s) => s.id === preset.next)
              ? preset.next
              : null;
          created = createCustomStyle(
            session.ydoc,
            {
              ...preset,
              basedOn: baseAvailable,
              next: nextAvailable,
            },
            session.localOrigin,
          );
        }
        if (created) {
          applyWordStyleToSelection(session, activeStoryId, created);
        }
      }, session.localOrigin);
      setMenuOpen(false);
      restoreActiveStoryFocus(activeStoryId, galleryRef.current);
    },
    [activeStoryId, disabled, session],
  );

  const handleOpenInspector = useCallback(() => {
    setMenuOpen(false);
    if (onOpenStylesInspector) {
      onOpenStylesInspector();
      return;
    }
    const activeView =
      viewService?.view ?? workbenchService?.workbench.activeView$.value;
    activeView?.showTool("styles");
  }, [onOpenStylesInspector, viewService, workbenchService]);

  const row1Cards = ribbonCards.slice(0, 3);
  const row2Cards = ribbonCards.slice(3, 5);
  const activeStyleLabel =
    sheet.styles.find((s) => s.id === activeParaStyleId)?.name ??
    activeParaStyleId;

  const renderQuickChip = (style: WordDocStyle) => {
    const isActive =
      style.kind === "character"
        ? activeCharStyleId === style.id
        : activeParaStyleId === style.id;
    const { textStyle, swatchCss } = describeStylePreview(sheet, style);

    return (
      <Button
        key={style.id}
        size="compact"
        variant={isActive ? "primary" : "secondary"}
        disabled={disabled}
        aria-pressed={isActive}
        data-testid={`word-doc-style-chip-${style.id}`}
        data-active={isActive ? "true" : "false"}
        style={{
          maxWidth: "5.75rem",
          minWidth: 0,
          paddingInline: "var(--mantine-spacing-xs)",
        }}
        onMouseDown={keepEditorFocus}
        onClick={() => handleApplyExisting(style)}
      >
        <Group gap="2xs" wrap="nowrap" align="center" miw={0}>
          {swatchCss ? (
            <span
              aria-hidden="true"
              style={{
                backgroundColor: swatchCss,
                border: "thin solid var(--myoxus-border-color)",
                borderRadius: "50%",
                display: "inline-block",
                flexShrink: 0,
                height: "0.45rem",
                width: "0.45rem",
              }}
            />
          ) : null}
          <span
            style={{
              ...textStyle,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          >
            {style.name}
          </span>
        </Group>
      </Button>
    );
  };

  return (
    <ToolbarRibbonGroup label={t["com.myoxus.word-doc.styles.title"]()}>
      <Stack ref={galleryRef} gap="2xs" data-testid="word-doc-style-gallery">
        <Group gap="2xs" wrap="nowrap">
          {row1Cards.map(renderQuickChip)}
        </Group>
        <Group gap="2xs" wrap="nowrap">
          {row2Cards.map(renderQuickChip)}
          <Menu
            rootOptions={{
              open: menuOpen,
              returnFocus: false,
              onOpenChange: setMenuOpen,
            }}
            items={
              <MenuScrollableSection>
                <MenuSectionLabel>
                  {t["com.myoxus.word-doc.styles.title"]()}
                </MenuSectionLabel>
                {allEditableStyles.map((style) => {
                  const isActive =
                    style.kind === "character"
                      ? activeCharStyleId === style.id
                      : activeParaStyleId === style.id;
                  const { textStyle } = describeStylePreview(sheet, style);
                  return (
                    <MenuItem
                      key={style.id}
                      checked={isActive}
                      data-testid={`word-doc-style-menu-item-${style.id}`}
                      onSelect={() => handleApplyExisting(style, true)}
                    >
                      <span style={textStyle}>{style.name}</span>
                    </MenuItem>
                  );
                })}
                {missingStandardPresets.length > 0 ? (
                  <>
                    <MenuSeparator />
                    {missingStandardPresets.map((preset) => (
                      <MenuItem
                        key={preset.id ?? preset.name}
                        data-testid={`word-doc-style-preset-${preset.id ?? preset.name}`}
                        onSelect={() => handleApplyPreset(preset)}
                      >
                        {preset.name}
                      </MenuItem>
                    ))}
                  </>
                ) : null}
                <MenuSeparator />
                <MenuItem
                  prefixIcon={<PaletteIcon />}
                  data-testid="word-doc-style-menu-open-inspector"
                  onSelect={handleOpenInspector}
                >
                  {t["com.myoxus.word-doc.styles.open-inspector"]()}
                </MenuItem>
              </MenuScrollableSection>
            }
          >
            <ToolbarRibbonSelect
              width="7.75rem"
              disabled={disabled}
              aria-label={`${t["com.myoxus.word-doc.styles.more"]()} · ${activeStyleLabel}`}
              tooltip={t["com.myoxus.word-doc.styles.more"]()}
              tooltipOptions={{ opened: menuOpen ? false : undefined }}
              data-testid="word-doc-style-gallery-more"
              onMouseDown={keepEditorFocus}
            >
              {t["com.myoxus.word-doc.styles.title"]()}
            </ToolbarRibbonSelect>
          </Menu>
          <IconButton
            size="xs"
            variant="plain"
            aria-label={t["com.myoxus.word-doc.styles.open-inspector"]()}
            tooltip={t["com.myoxus.word-doc.styles.open-inspector"]()}
            data-testid="word-doc-open-styles-inspector"
            onMouseDown={keepEditorFocus}
            onClick={handleOpenInspector}
          >
            <PaletteIcon />
          </IconButton>
        </Group>
      </Stack>
    </ToolbarRibbonGroup>
  );
}
