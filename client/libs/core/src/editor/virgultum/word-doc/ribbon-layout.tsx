// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  FrameIcon,
  InformationIcon,
  LayersIcon,
  Settings2Icon,
  TextBackgroundDuotoneIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Group,
  Menu,
  MenuItem,
  MenuScrollableSection,
  MenuSectionLabel,
  MenuSeparator,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
  ToolbarRibbonGroup,
  ToolbarRibbonRow,
  ToolbarRibbonSelect,
  ToolbarScrollGroup,
} from "@myoxus/ui-facade";
import {
  applyWordColorTintShade,
  BODY_STORY_ID,
  DEFAULT_WORD_THEME_COLORS,
  getWordDocMeta,
  rgbToHex,
  toPlainObject,
  WORD_HIGHLIGHT_BY_ID,
  type WordDocSession,
  type WordRgbTuple,
  type WordThemeColorSlot,
} from "@virgultum/content/word-doc";
import {
  DEFAULT_WORD_SECTION_PROPS,
  getPageBackground,
  getWatermark,
  insertSectionBreak,
  listDocumentSections,
  updatePageBackground,
  updateSectionPageSetup,
  WORD_DOC_PAPER_SIZES,
  type WordDocLineNumberRestart,
  type WordDocPaperPresetName,
  type WordDocSectionStart,
} from "@virgultum/content/word-doc/section-ops";
import {
  isBorderDrawn,
  type WordDocBorder,
  type WordDocBorders,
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

import { WordDocPropertiesDialog } from "./doc-properties-dialog";
import { WordDocPageSetupDialog } from "./page-setup-dialog";
import {
  deleteTextSelectionInSession,
  getResolvedTypingAttrsAt,
  resolveWordSelection,
  restoreWordStoryFocus,
} from "./selection-ops";
import { WordDocWatermarkDialog } from "./watermark-dialog";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;
type LayoutPopupId =
  | "margins"
  | "orientation"
  | "size"
  | "columns"
  | "breaks"
  | "lineNumbers"
  | "pageColor"
  | "pageBorders";
type QuickBorderPreset =
  "none" | "box" | "boxThick" | "boxDouble" | "topBottom";

const MARGIN_PRESETS = {
  normal: { top: 72, bottom: 72, left: 72, right: 72 },
  narrow: { top: 36, bottom: 36, left: 36, right: 36 },
  moderate: { top: 72, bottom: 72, left: 54, right: 54 },
  wide: { top: 72, bottom: 72, left: 144, right: 144 },
  mirrored: { top: 72, bottom: 72, left: 90, right: 72 },
} as const;

const PAPER_PRESET_NAMES = Object.keys(
  WORD_DOC_PAPER_SIZES,
) as WordDocPaperPresetName[];

export interface WordDocLayoutRibbonProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly activeSectionIndex: number;
  readonly readonly: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
}

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function isSameRgb(
  a: readonly [number, number, number] | null | undefined,
  b: readonly [number, number, number],
): boolean {
  return Boolean(a) && a![0] === b[0] && a![1] === b[1] && a![2] === b[2];
}

function matchesMarginPreset(
  sec: {
    marginTop: number;
    marginBottom: number;
    marginLeft: number;
    marginRight: number;
  },
  preset: { top: number; bottom: number; left: number; right: number },
): boolean {
  return (
    Math.abs(sec.marginTop - preset.top) < 1 &&
    Math.abs(sec.marginBottom - preset.bottom) < 1 &&
    Math.abs(sec.marginLeft - preset.left) < 1 &&
    Math.abs(sec.marginRight - preset.right) < 1
  );
}

function detectQuickBorderPreset(
  borders: WordDocBorders | null | undefined,
): QuickBorderPreset | null {
  if (!borders) return "none";
  const top = isBorderDrawn(borders.top);
  const bottom = isBorderDrawn(borders.bottom);
  const left = isBorderDrawn(borders.left);
  const right = isBorderDrawn(borders.right);
  if (!top && !bottom && !left && !right) return "none";
  if (top && bottom && !left && !right) return "topBottom";
  if (top && bottom && left && right) {
    const style = borders.top?.style;
    if (style === "double") return "boxDouble";
    if (style === "thick") return "boxThick";
    if (style === "single") return "box";
  }
  return null;
}

function buildQuickPageBorders(
  preset: QuickBorderPreset,
): WordDocBorders | null {
  if (preset === "none") return null;
  const rgb = WORD_HIGHLIGHT_BY_ID.get("gray50")?.rgb ?? [128, 128, 128];
  const color: [number, number, number] = [rgb[0], rgb[1], rgb[2]];
  const edge: WordDocBorder =
    preset === "boxThick"
      ? { style: "thick", width: 2.25, color, space: 24 }
      : preset === "boxDouble"
        ? { style: "double", width: 1.5, color, space: 24 }
        : { style: "single", width: 1, color, space: 24 };
  if (preset === "topBottom") {
    return { top: edge, bottom: edge };
  }
  return { top: edge, right: edge, bottom: edge, left: edge };
}

function resolveActivePageColorSwatchKey(
  pageColor: readonly [number, number, number] | null,
  preferredKey: string | null,
): string | null {
  if (!pageColor) return null;
  if (preferredKey) {
    if (preferredKey.startsWith("tint-")) {
      const slot = preferredKey.slice(5);
      const entry = DEFAULT_WORD_THEME_COLORS.find((e) => e.slot === slot);
      if (
        entry &&
        isSameRgb(pageColor, applyWordColorTintShade(entry.rgb, 0.8))
      ) {
        return preferredKey;
      }
    } else if (preferredKey.startsWith("base-")) {
      const slot = preferredKey.slice(5);
      const entry = DEFAULT_WORD_THEME_COLORS.find((e) => e.slot === slot);
      if (entry && isSameRgb(pageColor, entry.rgb)) {
        return preferredKey;
      }
    }
  }
  for (const entry of DEFAULT_WORD_THEME_COLORS) {
    if (isSameRgb(pageColor, applyWordColorTintShade(entry.rgb, 0.8))) {
      return `tint-${entry.slot}`;
    }
  }
  for (const entry of DEFAULT_WORD_THEME_COLORS) {
    if (isSameRgb(pageColor, entry.rgb)) {
      return `base-${entry.slot}`;
    }
  }
  return null;
}

/**
 * Full 2-row WordCraft **Layout** ribbon (`WD-07c`):
 * - **Page Setup:** Margins, Orientation, Paper Size, Columns, 5+ Break types
 *   (Page, Column, Section Next/Continuous/Even/Odd), Line Numbers, full Page
 *   Setup dialog.
 * - **Page Background:** Watermark dialog, Page Color picker, Page Borders.
 * - **Document:** Direct trigger for the unified Document Properties dialog
 *   (Title via `DocsService.changeDocTitle`, `CoreProps`, `CustomProp`, and
 *   `removePersonalInfo` / `removeDateTime` notice).
 */
export function WordDocLayoutRibbon({
  session,
  activeStoryId,
  activeSectionIndex,
  readonly,
  docId,
}: WordDocLayoutRibbonProps) {
  const t = useI18n();
  const disabled = readonly || session.readonly;
  const ribbonRef = useRef<HTMLDivElement | null>(null);
  const openingModalRef = useRef(false);
  const [tick, setTick] = useState(0);
  const [openPopup, setOpenPopup] = useState<LayoutPopupId | null>(null);
  const [selectedPageColorKey, setSelectedPageColorKey] = useState<
    string | null
  >(null);
  const [pageSetupOpen, setPageSetupOpen] = useState(false);
  const [watermarkOpen, setWatermarkOpen] = useState(false);
  const [propertiesOpen, setPropertiesOpen] = useState(false);

  useEffect(() => session.subscribe(() => setTick((v) => v + 1)), [session]);

  const restoreFocusSoon = useCallback(() => {
    if (typeof document === "undefined") return;
    requestAnimationFrame(() => {
      const workspace =
        ribbonRef.current?.closest<HTMLElement>(".word-doc-workspace") ?? null;
      const canvas =
        workspace?.querySelector<HTMLElement>(
          '[data-testid="word-doc-canvas-scroll"]',
        ) ?? workspace;
      restoreWordStoryFocus(canvas, session, activeStoryId);
    });
  }, [activeStoryId, session]);

  const {
    section,
    sectionCount,
    effectiveSectionIndex,
    pageColor,
    watermark,
    mirrorMargins,
  } = useMemo(() => {
    void tick;
    const sections = listDocumentSections(session.ydoc);
    const count = Math.max(1, sections.length);
    const clampedIdx = Math.min(Math.max(0, activeSectionIndex), count - 1);
    const sec = sections[clampedIdx]?.props ?? DEFAULT_WORD_SECTION_PROPS;
    const meta = getWordDocMeta(session.ydoc);
    const settings = toPlainObject(meta?.get("settings")) ?? {};
    return {
      section: sec,
      sectionCount: count,
      effectiveSectionIndex: clampedIdx,
      pageColor: getPageBackground(session.ydoc).pageColor ?? null,
      watermark: getWatermark(session.ydoc),
      mirrorMargins: Boolean(settings.mirrorMargins),
    };
  }, [activeSectionIndex, session, tick]);

  const makeMenuOptions = useCallback(
    (id: LayoutPopupId) => ({
      open: openPopup === id,
      returnFocus: false,
      onOpenChange: (open: boolean) => {
        setOpenPopup((prev) => (open ? id : prev === id ? null : prev));
        if (!open) {
          if (openingModalRef.current) {
            openingModalRef.current = false;
            return;
          }
          restoreFocusSoon();
        }
      },
    }),
    [openPopup, restoreFocusSoon],
  );

  const openPageSetupFromMenu = useCallback(() => {
    openingModalRef.current = true;
    setOpenPopup(null);
    setPageSetupOpen(true);
  }, []);

  const themeSlotLabels = useMemo<Record<WordThemeColorSlot, string>>(
    () => ({
      dk1: t["com.myoxus.word-doc.color.dk1"](),
      lt1: t["com.myoxus.word-doc.color.lt1"](),
      dk2: t["com.myoxus.word-doc.color.dk2"](),
      lt2: t["com.myoxus.word-doc.color.lt2"](),
      accent1: t["com.myoxus.word-doc.color.accent1"](),
      accent2: t["com.myoxus.word-doc.color.accent2"](),
      accent3: t["com.myoxus.word-doc.color.accent3"](),
      accent4: t["com.myoxus.word-doc.color.accent4"](),
      accent5: t["com.myoxus.word-doc.color.accent5"](),
      accent6: t["com.myoxus.word-doc.color.accent6"](),
      hlink: t["com.myoxus.word-doc.color.hlink"](),
      folHlink: t["com.myoxus.word-doc.color.fol-hlink"](),
    }),
    [t],
  );

  const handleInsertInlineBreak = useCallback(
    (kind: "page" | "column") => {
      if (disabled) return;
      const { storyId, paragraphs, startOffset, isRange } =
        resolveWordSelection(session, activeStoryId);
      const target = paragraphs[0];
      if (!target) return;

      const activeSel = session.selection;
      let targetBlockId = target.blockId;
      let insertOffset = startOffset;
      let nextOff = startOffset;

      session.transactLocal(() => {
        if (
          isRange &&
          activeSel?.kind === "text" &&
          activeSel.storyId === storyId
        ) {
          const collapsed = deleteTextSelectionInSession(
            session,
            storyId,
            activeSel,
          );
          targetBlockId = collapsed.blockId;
          insertOffset = collapsed.offset;
        }
        const typingAttrs = getResolvedTypingAttrsAt(
          session,
          storyId,
          targetBlockId,
          insertOffset,
        );
        nextOff = session.insertBreak(
          storyId,
          targetBlockId,
          insertOffset,
          kind,
          typingAttrs,
        );
      });
      session.setSelection({
        kind: "text",
        storyId,
        anchor: { blockId: targetBlockId, offset: nextOff },
        focus: { blockId: targetBlockId, offset: nextOff },
      });
      setOpenPopup(null);
      restoreFocusSoon();
    },
    [activeStoryId, disabled, restoreFocusSoon, session],
  );

  const handleInsertSectionBreak = useCallback(
    (start: WordDocSectionStart) => {
      if (disabled || activeStoryId !== BODY_STORY_ID) return;
      const { paragraphs, startOffset, isRange } = resolveWordSelection(
        session,
        BODY_STORY_ID,
      );
      const target = paragraphs[0];
      if (!target) return;

      let targetBlockId = target.blockId;
      let splitOffset = startOffset;
      const activeSel = session.selection;

      let newRightBlockId: string | undefined;
      session.ydoc.transact(() => {
        if (
          isRange &&
          activeSel?.kind === "text" &&
          activeSel.storyId === BODY_STORY_ID
        ) {
          const collapsed = deleteTextSelectionInSession(
            session,
            BODY_STORY_ID,
            activeSel,
          );
          targetBlockId = collapsed.blockId;
          splitOffset = collapsed.offset;
        }
        const result = insertSectionBreak(
          session.ydoc,
          targetBlockId,
          { start, splitAtOffset: splitOffset },
          session.localOrigin,
        );
        newRightBlockId = result.newRightBlockId;
      }, session.localOrigin);

      if (newRightBlockId) {
        session.setSelection({
          kind: "text",
          storyId: BODY_STORY_ID,
          anchor: { blockId: newRightBlockId, offset: 0 },
          focus: { blockId: newRightBlockId, offset: 0 },
        });
      }
      setOpenPopup(null);
      restoreFocusSoon();
    },
    [activeStoryId, disabled, restoreFocusSoon, session],
  );

  const canInsertSectionBreak = activeStoryId === BODY_STORY_ID;
  const activeBorderPreset = detectQuickBorderPreset(section.pageBorders);
  const activePageColorKey = resolveActivePageColorSwatchKey(
    pageColor,
    selectedPageColorKey,
  );
  const pageColorCss = pageColor ? rgbToHex(pageColor) : undefined;
  const pageColorBtnStyle: CssVarsStyle = pageColorCss
    ? { "--word-swatch-bg": pageColorCss }
    : {};

  return (
    <div ref={ribbonRef}>
      <ToolbarRibbonRow band="primary" data-testid="word-doc-ribbon-layout">
        <ToolbarScrollGroup>
          {/* Group 1: Page Setup */}
          <ToolbarRibbonGroup
            label={t["com.myoxus.word-doc.layout.group.page-setup"]()}
          >
            <Stack gap="2xs">
              {/* Row 1: Margins, Orientation, Size, Columns */}
              <Group gap="2xs" wrap="nowrap">
                <Menu
                  rootOptions={makeMenuOptions("margins")}
                  items={
                    <>
                      <MenuItem
                        checked={
                          !mirrorMargins &&
                          matchesMarginPreset(section, MARGIN_PRESETS.normal)
                        }
                        data-testid="word-doc-layout-margin-normal"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            {
                              margins: MARGIN_PRESETS.normal,
                              mirrorMargins: false,
                            },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t["com.myoxus.word-doc.layout.margins.normal"]()}
                      </MenuItem>
                      <MenuItem
                        checked={
                          !mirrorMargins &&
                          matchesMarginPreset(section, MARGIN_PRESETS.narrow)
                        }
                        data-testid="word-doc-layout-margin-narrow"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            {
                              margins: MARGIN_PRESETS.narrow,
                              mirrorMargins: false,
                            },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t["com.myoxus.word-doc.layout.margins.narrow"]()}
                      </MenuItem>
                      <MenuItem
                        checked={
                          !mirrorMargins &&
                          matchesMarginPreset(section, MARGIN_PRESETS.moderate)
                        }
                        data-testid="word-doc-layout-margin-moderate"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            {
                              margins: MARGIN_PRESETS.moderate,
                              mirrorMargins: false,
                            },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t["com.myoxus.word-doc.layout.margins.moderate"]()}
                      </MenuItem>
                      <MenuItem
                        checked={
                          !mirrorMargins &&
                          matchesMarginPreset(section, MARGIN_PRESETS.wide)
                        }
                        data-testid="word-doc-layout-margin-wide"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            {
                              margins: MARGIN_PRESETS.wide,
                              mirrorMargins: false,
                            },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t["com.myoxus.word-doc.layout.margins.wide"]()}
                      </MenuItem>
                      <MenuItem
                        checked={
                          mirrorMargins &&
                          matchesMarginPreset(section, MARGIN_PRESETS.mirrored)
                        }
                        data-testid="word-doc-layout-margin-mirrored"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            {
                              margins: MARGIN_PRESETS.mirrored,
                              mirrorMargins: true,
                            },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t["com.myoxus.word-doc.layout.margins.mirrored"]()}
                      </MenuItem>
                      <MenuSeparator />
                      <MenuItem onSelect={openPageSetupFromMenu}>
                        {t["com.myoxus.word-doc.layout.margins.custom"]()}
                      </MenuItem>
                    </>
                  }
                >
                  <ToolbarRibbonSelect
                    width="7.75rem"
                    disabled={disabled}
                    aria-label={t["com.myoxus.word-doc.layout.margins.label"]()}
                    tooltip={t["com.myoxus.word-doc.layout.margins.label"]()}
                    tooltipOptions={{
                      opened: openPopup === "margins" ? false : undefined,
                    }}
                    data-testid="word-doc-layout-margins"
                    onMouseDown={keepEditorFocus}
                  >
                    {t["com.myoxus.word-doc.layout.margins.label"]()}
                  </ToolbarRibbonSelect>
                </Menu>

                <Menu
                  rootOptions={makeMenuOptions("orientation")}
                  items={
                    <>
                      <MenuItem
                        checked={!section.landscape}
                        data-testid="word-doc-layout-portrait"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            { landscape: false },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t["com.myoxus.word-doc.layout.orientation.portrait"]()}
                      </MenuItem>
                      <MenuItem
                        checked={Boolean(section.landscape)}
                        data-testid="word-doc-layout-landscape"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            { landscape: true },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t[
                          "com.myoxus.word-doc.layout.orientation.landscape"
                        ]()}
                      </MenuItem>
                    </>
                  }
                >
                  <ToolbarRibbonSelect
                    width="7.25rem"
                    disabled={disabled}
                    aria-label={`${t["com.myoxus.word-doc.layout.orientation.label"]()} · ${
                      section.landscape
                        ? t[
                            "com.myoxus.word-doc.layout.orientation.landscape"
                          ]()
                        : t["com.myoxus.word-doc.layout.orientation.portrait"]()
                    }`}
                    tooltip={t[
                      "com.myoxus.word-doc.layout.orientation.label"
                    ]()}
                    tooltipOptions={{
                      opened: openPopup === "orientation" ? false : undefined,
                    }}
                    data-testid="word-doc-layout-orientation"
                    onMouseDown={keepEditorFocus}
                  >
                    {section.landscape
                      ? t["com.myoxus.word-doc.layout.orientation.landscape"]()
                      : t["com.myoxus.word-doc.layout.orientation.portrait"]()}
                  </ToolbarRibbonSelect>
                </Menu>

                <Menu
                  rootOptions={makeMenuOptions("size")}
                  items={
                    <MenuScrollableSection>
                      {PAPER_PRESET_NAMES.map((preset) => {
                        const [pw, ph] = WORD_DOC_PAPER_SIZES[preset];
                        const shortSide = Math.min(
                          section.pageW,
                          section.pageH,
                        );
                        const longSide = Math.max(section.pageW, section.pageH);
                        const isMatch =
                          Math.abs(shortSide - pw) < 2 &&
                          Math.abs(longSide - ph) < 2;
                        return (
                          <MenuItem
                            key={preset}
                            checked={isMatch}
                            data-testid={`word-doc-layout-size-${preset.replace(/[^A-Za-z0-9]/g, "")}`}
                            onSelect={() => {
                              updateSectionPageSetup(
                                session.ydoc,
                                effectiveSectionIndex,
                                { paperSize: preset },
                                session.localOrigin,
                              );
                              setOpenPopup(null);
                            }}
                          >
                            {preset}
                          </MenuItem>
                        );
                      })}
                      <MenuSeparator />
                      <MenuItem onSelect={openPageSetupFromMenu}>
                        {t["com.myoxus.word-doc.layout.size.more"]()}
                      </MenuItem>
                    </MenuScrollableSection>
                  }
                >
                  <ToolbarRibbonSelect
                    width="6rem"
                    disabled={disabled}
                    aria-label={t["com.myoxus.word-doc.layout.size.label"]()}
                    tooltip={t["com.myoxus.word-doc.layout.size.label"]()}
                    tooltipOptions={{
                      opened: openPopup === "size" ? false : undefined,
                    }}
                    data-testid="word-doc-layout-size"
                    onMouseDown={keepEditorFocus}
                  >
                    {t["com.myoxus.word-doc.layout.size.label"]()}
                  </ToolbarRibbonSelect>
                </Menu>

                <Menu
                  rootOptions={makeMenuOptions("columns")}
                  items={
                    <>
                      {[1, 2, 3, 4].map((count) => (
                        <MenuItem
                          key={count}
                          checked={section.columns.count === count}
                          data-testid={`word-doc-layout-cols-${count}`}
                          onSelect={() => {
                            updateSectionPageSetup(
                              session.ydoc,
                              effectiveSectionIndex,
                              { columns: { count } },
                              session.localOrigin,
                            );
                            setOpenPopup(null);
                          }}
                        >
                          {count === 1
                            ? t["com.myoxus.word-doc.layout.columns.count_one"](
                                {
                                  count,
                                },
                              )
                            : t[
                                "com.myoxus.word-doc.layout.columns.count_other"
                              ]({ count })}
                        </MenuItem>
                      ))}
                      <MenuSeparator />
                      <MenuItem
                        checked={Boolean(section.columns.separator)}
                        disabled={section.columns.count < 2}
                        data-testid="word-doc-layout-cols-separator"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            {
                              columns: {
                                separator: !section.columns.separator,
                              },
                            },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t["com.myoxus.word-doc.layout.columns.separator"]()}
                      </MenuItem>
                      <MenuItem onSelect={openPageSetupFromMenu}>
                        {t["com.myoxus.word-doc.layout.columns.more"]()}
                      </MenuItem>
                    </>
                  }
                >
                  <ToolbarRibbonSelect
                    width="6.5rem"
                    disabled={disabled}
                    aria-label={t["com.myoxus.word-doc.layout.columns.label"]()}
                    tooltip={t["com.myoxus.word-doc.layout.columns.label"]()}
                    tooltipOptions={{
                      opened: openPopup === "columns" ? false : undefined,
                    }}
                    data-testid="word-doc-layout-columns"
                    onMouseDown={keepEditorFocus}
                  >
                    {t["com.myoxus.word-doc.layout.columns.label"]()}
                  </ToolbarRibbonSelect>
                </Menu>
              </Group>

              {/* Row 2: Breaks (Page/Column/4 Section breaks), Line Numbers, Page Setup dialog */}
              <Group gap="2xs" wrap="nowrap">
                <Menu
                  rootOptions={makeMenuOptions("breaks")}
                  items={
                    <>
                      <MenuItem
                        data-testid="word-doc-layout-break-page"
                        onSelect={() => handleInsertInlineBreak("page")}
                      >
                        {t["com.myoxus.word-doc.canvas.page-break"]()}
                      </MenuItem>
                      <MenuItem
                        data-testid="word-doc-layout-break-column"
                        onSelect={() => handleInsertInlineBreak("column")}
                      >
                        {t["com.myoxus.word-doc.canvas.column-break"]()}
                      </MenuItem>
                      <MenuSeparator />
                      <MenuSectionLabel>
                        {t[
                          "com.myoxus.word-doc.layout.breaks.sections-heading"
                        ]()}
                      </MenuSectionLabel>
                      <MenuItem
                        disabled={!canInsertSectionBreak}
                        data-testid="word-doc-layout-break-section-next"
                        onSelect={() => handleInsertSectionBreak("nextPage")}
                      >
                        {t[
                          "com.myoxus.word-doc.layout.breaks.section-next-page"
                        ]()}
                      </MenuItem>
                      <MenuItem
                        disabled={!canInsertSectionBreak}
                        data-testid="word-doc-layout-break-section-continuous"
                        onSelect={() => handleInsertSectionBreak("continuous")}
                      >
                        {t[
                          "com.myoxus.word-doc.layout.breaks.section-continuous"
                        ]()}
                      </MenuItem>
                      <MenuItem
                        disabled={!canInsertSectionBreak}
                        data-testid="word-doc-layout-break-section-even"
                        onSelect={() => handleInsertSectionBreak("evenPage")}
                      >
                        {t["com.myoxus.word-doc.layout.breaks.section-even"]()}
                      </MenuItem>
                      <MenuItem
                        disabled={!canInsertSectionBreak}
                        data-testid="word-doc-layout-break-section-odd"
                        onSelect={() => handleInsertSectionBreak("oddPage")}
                      >
                        {t["com.myoxus.word-doc.layout.breaks.section-odd"]()}
                      </MenuItem>
                    </>
                  }
                >
                  <ToolbarRibbonSelect
                    width="7.25rem"
                    disabled={disabled}
                    aria-label={t["com.myoxus.word-doc.ribbon.breaks"]()}
                    tooltip={t["com.myoxus.word-doc.ribbon.breaks"]()}
                    tooltipOptions={{
                      opened: openPopup === "breaks" ? false : undefined,
                    }}
                    data-testid="word-doc-layout-breaks"
                    onMouseDown={keepEditorFocus}
                  >
                    {t["com.myoxus.word-doc.ribbon.breaks"]()}
                  </ToolbarRibbonSelect>
                </Menu>

                <Menu
                  rootOptions={makeMenuOptions("lineNumbers")}
                  items={
                    <>
                      {(
                        [
                          [
                            "none",
                            t["com.myoxus.word-doc.layout.line-numbers.none"](),
                          ],
                          [
                            "continuous",
                            t[
                              "com.myoxus.word-doc.layout.line-numbers.continuous"
                            ](),
                          ],
                          [
                            "page",
                            t[
                              "com.myoxus.word-doc.layout.line-numbers.restart-page"
                            ](),
                          ],
                          [
                            "section",
                            t[
                              "com.myoxus.word-doc.layout.line-numbers.restart-section"
                            ](),
                          ],
                        ] as const
                      ).map(([mode, label]) => {
                        const isActive =
                          mode === "none"
                            ? !section.lineNumbers
                            : section.lineNumbers?.restart === mode;
                        return (
                          <MenuItem
                            key={mode}
                            checked={isActive}
                            data-testid={`word-doc-layout-linenum-${mode}`}
                            onSelect={() => {
                              updateSectionPageSetup(
                                session.ydoc,
                                effectiveSectionIndex,
                                {
                                  lineNumbers:
                                    mode === "none"
                                      ? null
                                      : {
                                          restart:
                                            mode as WordDocLineNumberRestart,
                                          start:
                                            section.lineNumbers?.start ?? 1,
                                          countBy:
                                            section.lineNumbers?.countBy ?? 1,
                                          distance:
                                            section.lineNumbers?.distance ?? 0,
                                        },
                                },
                                session.localOrigin,
                              );
                              setOpenPopup(null);
                            }}
                          >
                            {label}
                          </MenuItem>
                        );
                      })}
                    </>
                  }
                >
                  <ToolbarRibbonSelect
                    width="9.25rem"
                    disabled={disabled}
                    aria-label={t[
                      "com.myoxus.word-doc.layout.line-numbers.label"
                    ]()}
                    tooltip={t[
                      "com.myoxus.word-doc.layout.line-numbers.label"
                    ]()}
                    tooltipOptions={{
                      opened: openPopup === "lineNumbers" ? false : undefined,
                    }}
                    data-testid="word-doc-layout-line-numbers"
                    onMouseDown={keepEditorFocus}
                  >
                    {t["com.myoxus.word-doc.layout.line-numbers.label"]()}
                  </ToolbarRibbonSelect>
                </Menu>

                <Button
                  size="compact"
                  variant="plain"
                  prefix={<Settings2Icon />}
                  disabled={disabled}
                  data-testid="word-doc-layout-open-page-setup"
                  onMouseDown={keepEditorFocus}
                  onClick={() => setPageSetupOpen(true)}
                >
                  {t["com.myoxus.word-doc.layout.group.page-setup"]()}
                </Button>
              </Group>
            </Stack>
          </ToolbarRibbonGroup>

          {/* Group 2: Page Background */}
          <ToolbarRibbonGroup
            label={t["com.myoxus.word-doc.layout.group.page-background"]()}
          >
            <Stack gap="2xs">
              <Group gap="2xs" wrap="nowrap">
                <Button
                  size="compact"
                  variant={watermark ? "secondary" : "plain"}
                  prefix={<LayersIcon />}
                  disabled={disabled}
                  aria-pressed={Boolean(watermark)}
                  data-testid="word-doc-layout-open-watermark"
                  onMouseDown={keepEditorFocus}
                  onClick={() => setWatermarkOpen(true)}
                >
                  {t["com.myoxus.word-doc.layout.watermark.label"]()}
                </Button>

                <Popover
                  open={openPopup === "pageColor"}
                  returnFocus={false}
                  onOpenChange={(open) => {
                    setOpenPopup((prev) =>
                      open ? "pageColor" : prev === "pageColor" ? null : prev,
                    );
                    if (!open) restoreFocusSoon();
                  }}
                >
                  <PopoverTarget>
                    <Button
                      size="compact"
                      variant={pageColor ? "secondary" : "plain"}
                      disabled={disabled}
                      data-testid="word-doc-layout-page-color"
                      onMouseDown={keepEditorFocus}
                      onClick={() =>
                        setOpenPopup((prev) =>
                          prev === "pageColor" ? null : "pageColor",
                        )
                      }
                    >
                      <Group gap="2xs" wrap="nowrap" align="center">
                        <span
                          className="word-doc-swatch-indicator-icon"
                          style={pageColorBtnStyle}
                        >
                          <TextBackgroundDuotoneIcon />
                        </span>
                        <span>
                          {t["com.myoxus.word-doc.layout.page-color.label"]()}
                        </span>
                      </Group>
                    </Button>
                  </PopoverTarget>
                  <PopoverContent>
                    <Stack gap="xs" p="xs">
                      <Group justify="space-between" align="center">
                        <MyoxusText
                          typographySlot="label-compact"
                          tone="secondary"
                        >
                          {t["com.myoxus.word-doc.layout.page-color.label"]()}
                        </MyoxusText>
                        <Button
                          size="compact"
                          variant={!pageColor ? "secondary" : "plain"}
                          aria-pressed={!pageColor}
                          data-testid="word-doc-layout-page-color-none"
                          onMouseDown={keepEditorFocus}
                          onClick={() => {
                            setSelectedPageColorKey(null);
                            updatePageBackground(
                              session.ydoc,
                              { pageColor: null },
                              session.localOrigin,
                            );
                            setOpenPopup(null);
                            restoreFocusSoon();
                          }}
                        >
                          {t["com.myoxus.word-doc.layout.page-color.none"]()}
                        </Button>
                      </Group>
                      {/* Soft paper tints (80% toward white) + full theme palette */}
                      <div className="word-doc-color-matrix">
                        <div className="word-doc-color-row">
                          {DEFAULT_WORD_THEME_COLORS.map((entry) => {
                            const tinted: WordRgbTuple =
                              applyWordColorTintShade(entry.rgb, 0.8);
                            const swatchKey = `tint-${entry.slot}`;
                            const isSelected = activePageColorKey === swatchKey;
                            const swatchStyle: CssVarsStyle = {
                              "--word-swatch-bg": rgbToHex(tinted),
                              ...(isSelected
                                ? {
                                    outline:
                                      "0.125rem solid var(--mantine-primary-color-filled)",
                                    outlineOffset: "0.0625rem",
                                  }
                                : {}),
                            };
                            return (
                              <button
                                key={swatchKey}
                                type="button"
                                className="word-doc-color-swatch"
                                style={swatchStyle}
                                title={themeSlotLabels[entry.slot]}
                                aria-label={themeSlotLabels[entry.slot]}
                                aria-pressed={isSelected}
                                data-testid={`word-doc-layout-page-color-tint-${entry.slot}`}
                                onMouseDown={keepEditorFocus}
                                onClick={() => {
                                  setSelectedPageColorKey(swatchKey);
                                  updatePageBackground(
                                    session.ydoc,
                                    {
                                      pageColor: [
                                        tinted[0],
                                        tinted[1],
                                        tinted[2],
                                      ],
                                    },
                                    session.localOrigin,
                                  );
                                  setOpenPopup(null);
                                  restoreFocusSoon();
                                }}
                              />
                            );
                          })}
                        </div>
                        <div className="word-doc-color-row">
                          {DEFAULT_WORD_THEME_COLORS.map((entry) => {
                            const swatchKey = `base-${entry.slot}`;
                            const isSelected = activePageColorKey === swatchKey;
                            const swatchStyle: CssVarsStyle = {
                              "--word-swatch-bg": rgbToHex(entry.rgb),
                              ...(isSelected
                                ? {
                                    outline:
                                      "0.125rem solid var(--mantine-primary-color-filled)",
                                    outlineOffset: "0.0625rem",
                                  }
                                : {}),
                            };
                            return (
                              <button
                                key={swatchKey}
                                type="button"
                                className="word-doc-color-swatch"
                                style={swatchStyle}
                                title={themeSlotLabels[entry.slot]}
                                aria-label={themeSlotLabels[entry.slot]}
                                aria-pressed={isSelected}
                                data-testid={`word-doc-layout-page-color-${entry.slot}`}
                                onMouseDown={keepEditorFocus}
                                onClick={() => {
                                  setSelectedPageColorKey(swatchKey);
                                  updatePageBackground(
                                    session.ydoc,
                                    {
                                      pageColor: [
                                        entry.rgb[0],
                                        entry.rgb[1],
                                        entry.rgb[2],
                                      ],
                                    },
                                    session.localOrigin,
                                  );
                                  setOpenPopup(null);
                                  restoreFocusSoon();
                                }}
                              />
                            );
                          })}
                        </div>
                      </div>
                    </Stack>
                  </PopoverContent>
                </Popover>
              </Group>

              <Group gap="2xs" wrap="nowrap">
                <Menu
                  rootOptions={makeMenuOptions("pageBorders")}
                  items={
                    <>
                      <MenuItem
                        checked={activeBorderPreset === "none"}
                        data-testid="word-doc-layout-border-none"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            { pageBorders: buildQuickPageBorders("none") },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t["com.myoxus.word-doc.layout.page-borders.none"]()}
                      </MenuItem>
                      <MenuItem
                        checked={activeBorderPreset === "box"}
                        data-testid="word-doc-layout-border-box"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            { pageBorders: buildQuickPageBorders("box") },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t["com.myoxus.word-doc.layout.page-borders.box"]()}
                      </MenuItem>
                      <MenuItem
                        checked={activeBorderPreset === "boxThick"}
                        data-testid="word-doc-layout-border-thick"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            { pageBorders: buildQuickPageBorders("boxThick") },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t[
                          "com.myoxus.word-doc.layout.page-borders.box-thick"
                        ]()}
                      </MenuItem>
                      <MenuItem
                        checked={activeBorderPreset === "boxDouble"}
                        data-testid="word-doc-layout-border-double"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            { pageBorders: buildQuickPageBorders("boxDouble") },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t[
                          "com.myoxus.word-doc.layout.page-borders.box-double"
                        ]()}
                      </MenuItem>
                      <MenuItem
                        checked={activeBorderPreset === "topBottom"}
                        data-testid="word-doc-layout-border-top-bottom"
                        onSelect={() => {
                          updateSectionPageSetup(
                            session.ydoc,
                            effectiveSectionIndex,
                            {
                              pageBorders: buildQuickPageBorders("topBottom"),
                            },
                            session.localOrigin,
                          );
                          setOpenPopup(null);
                        }}
                      >
                        {t[
                          "com.myoxus.word-doc.layout.page-borders.top-bottom"
                        ]()}
                      </MenuItem>
                      <MenuSeparator />
                      <MenuItem onSelect={openPageSetupFromMenu}>
                        {t["com.myoxus.word-doc.layout.group.page-setup"]()}
                      </MenuItem>
                    </>
                  }
                >
                  <ToolbarRibbonSelect
                    width="9.5rem"
                    disabled={disabled}
                    aria-label={t[
                      "com.myoxus.word-doc.layout.page-borders.label"
                    ]()}
                    tooltip={t[
                      "com.myoxus.word-doc.layout.page-borders.label"
                    ]()}
                    tooltipOptions={{
                      opened: openPopup === "pageBorders" ? false : undefined,
                    }}
                    data-testid="word-doc-layout-page-borders"
                    onMouseDown={keepEditorFocus}
                  >
                    <Group gap="2xs" wrap="nowrap" align="center">
                      <FrameIcon />
                      <span>
                        {t["com.myoxus.word-doc.layout.page-borders.label"]()}
                      </span>
                    </Group>
                  </ToolbarRibbonSelect>
                </Menu>
              </Group>
            </Stack>
          </ToolbarRibbonGroup>

          {/* Group 3: Document Properties */}
          <ToolbarRibbonGroup
            label={t["com.myoxus.word-doc.layout.group.document"]()}
          >
            <Stack gap="2xs">
              <Group gap="2xs" wrap="nowrap">
                <Button
                  size="compact"
                  variant="plain"
                  prefix={<InformationIcon />}
                  data-testid="word-doc-layout-open-properties"
                  onMouseDown={keepEditorFocus}
                  onClick={() => setPropertiesOpen(true)}
                >
                  {t["com.myoxus.word-doc.layout.properties.title"]()}
                </Button>
              </Group>
              <Group gap="2xs" wrap="nowrap" align="center">
                <Badge
                  tone="neutral"
                  data-testid="word-doc-layout-section-badge"
                >
                  {t["com.myoxus.word-doc.status.section"]({
                    index: `${effectiveSectionIndex + 1} / ${sectionCount}`,
                  })}
                </Badge>
              </Group>
            </Stack>
          </ToolbarRibbonGroup>
        </ToolbarScrollGroup>
      </ToolbarRibbonRow>

      <WordDocPageSetupDialog
        open={pageSetupOpen}
        onOpenChange={setPageSetupOpen}
        session={session}
        sectionIndex={effectiveSectionIndex}
        readonly={disabled}
        onRestoreEditorFocus={restoreFocusSoon}
      />

      <WordDocWatermarkDialog
        open={watermarkOpen}
        onOpenChange={setWatermarkOpen}
        session={session}
        readonly={disabled}
        onRestoreEditorFocus={restoreFocusSoon}
      />

      <WordDocPropertiesDialog
        open={propertiesOpen}
        onOpenChange={setPropertiesOpen}
        session={session}
        docId={docId}
        readonly={disabled}
        onRestoreEditorFocus={restoreFocusSoon}
      />
    </div>
  );
}
