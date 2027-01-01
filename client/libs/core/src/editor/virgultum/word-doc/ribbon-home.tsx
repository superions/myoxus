// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  AlignJustifyIcon,
  ArrowLeftSmallIcon,
  ArrowRightSmallIcon,
  BoldIcon,
  BulletedListIcon,
  CopyIcon,
  DirectionPanelIcon,
  EraserIcon,
  GlobeIcon,
  HighLightLinearIcon,
  ItalicIcon,
  LineStyleIcon,
  LinkIcon,
  MinusIcon,
  NumberedListIcon,
  PasteIcon,
  PlusIcon,
  RedoIcon,
  ScissorsIcon,
  StrikeThroughIcon,
  TextAlignCenterIcon,
  TextAlignLeftIcon,
  TextAlignRightIcon,
  TextBackgroundDuotoneIcon,
  TextColorIcon,
  TextTypeIcon,
  UnderLineIcon,
  UndoIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Divider,
  Group,
  IconButton,
  Input,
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
  DEFAULT_WORD_THEME_COLORS,
  getParagraphDelta,
  normalizeTextSelectionOrder,
  parseRgbHex,
  resolveWordTextColorCss,
  rgbToHex,
  sanitizeWordBcp47Lang,
  sanitizeWordFontName,
  WORD_FONT_SIZE_PRESETS_PT,
  WORD_HIGHLIGHT_BY_ID,
  WORD_HIGHLIGHT_PALETTE,
  WORD_THEME_TINT_SHADE_STEPS,
  WORD_UNDERLINE_STYLES,
  type WordDocAlign,
  type WordDocCharProps,
  type WordDocParaProps,
  type WordDocSession,
  type WordHighlightId,
  type WordRgbTuple,
  type WordTextColor,
  type WordThemeColorSlot,
  type WordUnderlineStyle,
} from "@virgultum/content/word-doc";
import {
  getWordDocStyleSheet,
  resolveEffectiveParaProps,
  type WordDocBorders,
} from "@virgultum/content/word-doc/styles-ops";
import { TextUtils } from "@virgultum/editor/blocks/surface";
import {
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

import { WordDocFormatPainterSlot } from "./format-painter-slot";
import {
  applyWordCharPatch,
  clearWordFormatting,
  deleteTextSelectionInSession,
  findInteriorWordBounds,
  getResolvedTypingAttrsAt,
  inspectActiveWordFormatting,
  paragraphAlignedText,
  resolveWordSelection,
  subscribePendingTypingMarks,
} from "./selection-ops";
import { WordDocStyleGallerySlot } from "./style-gallery-slot";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;

type CaseTransformMode =
  "sentence" | "lower" | "upper" | "capitalize" | "toggle";

type BorderPresetKind =
  "bottom" | "top" | "left" | "right" | "outside" | "none";

type RibbonPopupId =
  | "font"
  | "size"
  | "case"
  | "underline"
  | "color"
  | "highlight"
  | "spacing"
  | "borders"
  | "breaks"
  | "lang";

const PROOFING_LANGUAGES = [
  { code: "en-US", label: "English (US)" },
  { code: "en-GB", label: "English (UK)" },
  { code: "de-DE", label: "Deutsch (DE)" },
  { code: "fr-FR", label: "Français (FR)" },
  { code: "es-ES", label: "Español (ES)" },
  { code: "he-IL", label: "עברית (HE)" },
  { code: "ar-SA", label: "العربية (AR)" },
] as const;

const LINE_SPACING_PRESETS = [1.0, 1.15, 1.5, 2.0] as const;
const LETTER_RE = /\p{L}/u;
const WORD_SEP_RE = /[\s\u00A0\-–—/]/u;

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function readServerFontFamilies(): string[] {
  try {
    return TextUtils.getFontFamilies();
  } catch {
    return [];
  }
}

/**
 * Transform Unicode text case while tracking sentence/word boundary state
 * explicitly across multiple formatted runs (never slicing mid-surrogate or
 * losing context after long whitespace).
 */
function transformSegmentCase(
  input: string,
  mode: CaseTransformMode,
  locale: string,
  state: { atSentenceStart: boolean; atWordStart: boolean },
): string {
  if (mode === "lower") return input.toLocaleLowerCase(locale);
  if (mode === "upper") return input.toLocaleUpperCase(locale);
  if (mode === "toggle") {
    let out = "";
    for (const ch of input) {
      const up = ch.toLocaleUpperCase(locale);
      const lo = ch.toLocaleLowerCase(locale);
      out += ch === up ? lo : up;
    }
    return out;
  }

  let out = "";
  for (const ch of input) {
    if (mode === "sentence") {
      if (LETTER_RE.test(ch)) {
        out += state.atSentenceStart
          ? ch.toLocaleUpperCase(locale)
          : ch.toLocaleLowerCase(locale);
        state.atSentenceStart = false;
      } else {
        out += ch;
        if (ch === "." || ch === "!" || ch === "?" || ch === "\n") {
          state.atSentenceStart = true;
        }
      }
    } else {
      // "capitalize"
      if (LETTER_RE.test(ch)) {
        out += state.atWordStart
          ? ch.toLocaleUpperCase(locale)
          : ch.toLocaleLowerCase(locale);
        state.atWordStart = false;
      } else {
        out += ch;
        if (WORD_SEP_RE.test(ch)) {
          state.atWordStart = true;
        }
      }
    }
  }
  return out;
}

function buildBorderPreset(kind: BorderPresetKind): WordDocBorders | null {
  if (kind === "none") return null;
  const borderRgb = WORD_HIGHLIGHT_BY_ID.get("gray50")?.rgb ?? [128, 128, 128];
  const edge = {
    style: "single" as const,
    width: 0.75,
    color: [borderRgb[0], borderRgb[1], borderRgb[2]] as [
      number,
      number,
      number,
    ],
    space: 4,
  };
  switch (kind) {
    case "bottom":
      return { bottom: edge };
    case "top":
      return { top: edge };
    case "left":
      return { left: edge };
    case "right":
      return { right: edge };
    case "outside":
      return { top: edge, right: edge, bottom: edge, left: edge };
  }
}

export interface WordDocHomeRibbonProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly showFormattingMarks: boolean;
  readonly onToggleFormattingMarks: () => void;
  readonly onOpenTabsDialog: () => void;
  readonly onOpenLinkEditor: (anchorEl: HTMLElement | null) => void;
  readonly onOpenStylesInspector?: () => void;
  readonly onClipboardCut: () => void;
  readonly onClipboardCopy: () => void;
  readonly onClipboardPaste: () => void;
  readonly onRestoreEditorFocus?: () => void;
}

/**
 * Full 2-row WordCraft **Start / Home** ribbon composed exclusively from
 * `@myoxus/ui-facade` primitives (`ToolbarRibbonRow`, `ToolbarScrollGroup`,
 * `ToolbarRibbonGroup`, `ToolbarRibbonSelect`, `IconButton`, `Menu`, `Popover`)
 * and `@virgultum/content/word-doc` palette tables via CSS custom properties
 * (zero raw color literals, zero hardcoded `px`).
 */
export function WordDocHomeRibbon({
  session,
  activeStoryId,
  readonly,
  showFormattingMarks,
  onToggleFormattingMarks,
  onOpenTabsDialog,
  onOpenLinkEditor,
  onOpenStylesInspector,
  onClipboardCut,
  onClipboardCopy,
  onClipboardPaste,
  onRestoreEditorFocus,
}: WordDocHomeRibbonProps) {
  const t = useI18n();
  const [openPopup, setOpenPopup] = useState<RibbonPopupId | null>(null);
  const [customHexInput, setCustomHexInput] = useState("");
  const [pendingMarkTick, setPendingMarkTick] = useState(0);

  useEffect(
    () =>
      subscribePendingTypingMarks(session, () => {
        setPendingMarkTick((v) => v + 1);
      }),
    [session],
  );
  void pendingMarkTick;

  const disabled = readonly || session.readonly;
  const active = inspectActiveWordFormatting(session, activeStoryId);
  const activeChar = active.char;
  const activePara = active.para;
  const firstSelectedPara = resolveWordSelection(session, activeStoryId)
    .paragraphs[0];

  const restoreFocusSoon = useCallback(() => {
    if (!onRestoreEditorFocus) return;
    requestAnimationFrame(() => onRestoreEditorFocus());
  }, [onRestoreEditorFocus]);

  const closePopupAndFocus = useCallback(() => {
    setOpenPopup(null);
    restoreFocusSoon();
  }, [restoreFocusSoon]);

  const makeMenuRootOptions = useCallback(
    (id: RibbonPopupId, skipRestoreRef?: { current: boolean }) => ({
      open: openPopup === id,
      returnFocus: false,
      onOpenChange: (open: boolean) => {
        setOpenPopup((prev) => (open ? id : prev === id ? null : prev));
        if (!open) {
          if (skipRestoreRef?.current) {
            skipRestoreRef.current = false;
            return;
          }
          restoreFocusSoon();
        }
      },
    }),
    [openPopup, restoreFocusSoon],
  );

  // Track whether closing the Spacing menu is launching the Tabs modal.
  const openingModalRef = useMemo(() => ({ current: false }), []);

  const serverFonts = readServerFontFamilies();
  const currentFont = activeChar?.font?.trim() || "";
  const matchedServerFont = useMemo(() => {
    if (!currentFont) return undefined;
    const lower = currentFont.toLowerCase();
    return serverFonts.find((f) => f.trim().toLowerCase() === lower);
  }, [currentFont, serverFonts]);
  const importedFontName =
    currentFont && !matchedServerFont ? currentFont : null;

  const defaultFontLabel = t["com.myoxus.editor.toolbar.font-default"]();
  const fontLabel = matchedServerFont ?? importedFontName ?? defaultFontLabel;
  const currentSizePt = activeChar?.size ?? 11;

  const numberFormatter = useMemo(
    () =>
      new Intl.NumberFormat(t.language, {
        maximumFractionDigits: 2,
      }),
    [t.language],
  );
  const formattedCurrentSize = numberFormatter.format(
    Math.round(currentSizePt * 10) / 10,
  );

  const applyCharPatch = useCallback(
    (patch: Record<string, unknown>) => {
      if (disabled) return;
      applyWordCharPatch(session, activeStoryId, patch);
    },
    [activeStoryId, disabled, session],
  );

  const applyParaPatch = useCallback(
    (patch: Partial<Record<keyof WordDocParaProps, unknown>>) => {
      if (disabled) return;
      const { storyId, paragraphs } = resolveWordSelection(
        session,
        activeStoryId,
      );
      if (paragraphs.length === 0) return;
      session.transactLocal(() => {
        for (const para of paragraphs) {
          session.setParagraphProps(storyId, para.blockId, patch);
        }
      });
    },
    [activeStoryId, disabled, session],
  );

  const applyVisualAlign = useCallback(
    (visual: "left" | "center" | "right" | "justify") => {
      if (disabled) return;
      const { storyId, paragraphs } = resolveWordSelection(
        session,
        activeStoryId,
      );
      if (paragraphs.length === 0) return;
      const sheet = getWordDocStyleSheet(session.ydoc);
      session.transactLocal(() => {
        for (const para of paragraphs) {
          const isRtl = Boolean(
            resolveEffectiveParaProps(sheet, para.props).resolved.bidi,
          );
          const logical: WordDocAlign =
            isRtl && visual === "left"
              ? "right"
              : isRtl && visual === "right"
                ? "left"
                : visual;
          session.setParagraphProps(storyId, para.blockId, { align: logical });
        }
      });
    },
    [activeStoryId, disabled, session],
  );

  const handleSelectFont = useCallback(
    (family: string | null) => {
      if (family === null) {
        applyCharPatch({ font: null });
        return;
      }
      const safe = sanitizeWordFontName(family);
      if (!safe) return;
      applyCharPatch({ font: safe });
    },
    [applyCharPatch],
  );

  const handleSelectSize = useCallback(
    (sizePt: number) => {
      if (!Number.isFinite(sizePt) || sizePt < 1 || sizePt > 1638) return;
      applyCharPatch({ size: sizePt });
    },
    [applyCharPatch],
  );

  const handleStepSize = useCallback(
    (dir: -1 | 1) => {
      if (disabled) return;
      const minPreset = WORD_FONT_SIZE_PRESETS_PT[0]!;
      const maxPreset =
        WORD_FONT_SIZE_PRESETS_PT[WORD_FONT_SIZE_PRESETS_PT.length - 1]!;
      let next: number;
      if (dir > 0) {
        if (currentSizePt >= maxPreset) {
          next = Math.min(1638, Math.floor(currentSizePt) + 2);
        } else {
          next =
            WORD_FONT_SIZE_PRESETS_PT.find((s) => s > currentSizePt) ??
            maxPreset;
        }
      } else {
        if (currentSizePt <= minPreset) {
          next = Math.max(1, Math.ceil(currentSizePt) - 1);
        } else {
          next =
            [...WORD_FONT_SIZE_PRESETS_PT]
              .reverse()
              .find((s) => s < currentSizePt) ?? minPreset;
        }
      }
      if (next !== currentSizePt) {
        handleSelectSize(next);
      }
    },
    [currentSizePt, disabled, handleSelectSize],
  );

  const handleTransformCase = useCallback(
    (mode: CaseTransformMode) => {
      if (disabled) return;
      const { storyId, paragraphs, startOffset, endOffset, isRange } =
        resolveWordSelection(session, activeStoryId);
      if (paragraphs.length === 0) return;

      const savedSel = session.selection;
      let finalEndDelta = 0;
      let collapsedNextOffset: number | null = null;

      session.transactLocal(() => {
        paragraphs.forEach((para, idx) => {
          const aligned = paragraphAlignedText(session, storyId, para.blockId);
          let from = idx === 0 ? startOffset : 0;
          let to = idx === paragraphs.length - 1 ? endOffset : aligned.length;
          if (!isRange) {
            const wordBounds = findInteriorWordBounds(aligned, startOffset);
            if (!wordBounds) return;
            from = wordBounds.from;
            to = wordBounds.to;
          }
          if (to <= from) return;

          const delta = getParagraphDelta(session.ydoc, storyId, para.blockId);
          const segments: Array<{
            readonly pos: number;
            readonly len: number;
            readonly text: string;
            readonly attrs?: WordDocCharProps;
          }> = [];
          let pos = 0;
          for (const op of delta) {
            const len = typeof op.insert === "string" ? op.insert.length : 1;
            const opEnd = pos + len;
            const isDeletedRun =
              typeof op.attributes?.del === "string" &&
              op.attributes.del.trim().length > 0;
            if (
              typeof op.insert === "string" &&
              !isDeletedRun &&
              opEnd > from &&
              pos < to
            ) {
              const s = Math.max(from, pos);
              const e = Math.min(to, opEnd);
              segments.push({
                pos: s,
                len: e - s,
                text: op.insert.slice(s - pos, e - pos),
                attrs: op.attributes ? { ...op.attributes } : undefined,
              });
            }
            pos = opEnd;
          }
          if (segments.length === 0) return;

          const boundaryState = { atSentenceStart: true, atWordStart: true };
          const replacements: Array<{
            readonly pos: number;
            readonly len: number;
            readonly nextText: string;
            readonly attrs?: WordDocCharProps;
          }> = [];
          for (const seg of segments) {
            const nextText = transformSegmentCase(
              seg.text,
              mode,
              t.language,
              boundaryState,
            );
            if (nextText !== seg.text) {
              replacements.push({
                pos: seg.pos,
                len: seg.len,
                nextText,
                attrs: seg.attrs,
              });
            }
          }
          if (replacements.length === 0) return;

          let paraDelta = 0;
          let actualOffsetDeltaBeforeCaret = 0;
          for (let i = replacements.length - 1; i >= 0; i -= 1) {
            const item = replacements[i]!;
            const delRes = session.deleteRangeWithResult(
              storyId,
              para.blockId,
              item.pos,
              item.len,
            );
            session.insertText(
              storyId,
              para.blockId,
              delRes.endOffsetAfter,
              item.nextText,
              item.attrs,
            );
            const netDelta = item.nextText.length - delRes.removedCount;
            paraDelta += netDelta;
            if (!isRange && item.pos + item.len <= startOffset) {
              actualOffsetDeltaBeforeCaret += netDelta;
            }
          }
          if (idx === paragraphs.length - 1) {
            finalEndDelta = paraDelta;
          }
          if (!isRange) {
            collapsedNextOffset = Math.max(
              from,
              Math.min(
                to + paraDelta,
                startOffset + actualOffsetDeltaBeforeCaret,
              ),
            );
          }
        });
      });

      if (savedSel?.kind === "text" && savedSel.storyId === storyId) {
        if (isRange) {
          const { start, end } = normalizeTextSelectionOrder(
            session.ydoc,
            savedSel,
          );
          const adjustedEnd = Math.max(0, end.offset + finalEndDelta);
          session.setSelection({
            kind: "text",
            storyId: savedSel.storyId,
            anchor: start,
            focus: { blockId: end.blockId, offset: adjustedEnd },
          });
        } else if (collapsedNextOffset !== null) {
          session.setSelection({
            kind: "text",
            storyId: savedSel.storyId,
            anchor: {
              blockId: savedSel.anchor.blockId,
              offset: collapsedNextOffset,
            },
            focus: {
              blockId: savedSel.focus.blockId,
              offset: collapsedNextOffset,
            },
          });
        }
      }
    },
    [activeStoryId, disabled, session, t.language],
  );

  const handleClearFormatting = useCallback(() => {
    if (disabled) return;
    clearWordFormatting(session, activeStoryId);
  }, [activeStoryId, disabled, session]);

  const handleToggleList = useCallback(
    (target: "bullet" | "decimal") => {
      if (disabled) return;
      const { storyId, paragraphs } = resolveWordSelection(
        session,
        activeStoryId,
      );
      if (paragraphs.length === 0) return;
      const nextKind = active.listKind === target ? "none" : target;
      const level = activePara?.numbering?.level ?? 0;
      session.transactLocal(() => {
        for (const para of paragraphs) {
          session.toggleList(storyId, para.blockId, nextKind, level);
        }
      });
    },
    [
      active.listKind,
      activePara?.numbering?.level,
      activeStoryId,
      disabled,
      session,
    ],
  );

  const handleStepIndent = useCallback(
    (dir: -1 | 1) => {
      if (disabled) return;
      const { storyId, paragraphs } = resolveWordSelection(
        session,
        activeStoryId,
      );
      if (paragraphs.length === 0) return;
      const sheet = getWordDocStyleSheet(session.ydoc);
      session.transactLocal(() => {
        for (const para of paragraphs) {
          const resolved = resolveEffectiveParaProps(
            sheet,
            para.props,
          ).resolved;
          if (resolved.numbering) {
            const nextLevel = Math.max(
              0,
              Math.min(8, resolved.numbering.level + dir),
            );
            session.setParagraphProps(storyId, para.blockId, {
              numbering: { num: resolved.numbering.num, level: nextLevel },
              indentLeft: null,
            });
          } else {
            const nextIndent = Math.max(
              0,
              Math.min(
                720,
                Math.round((resolved.indentLeft + dir * 36) / 6) * 6,
              ),
            );
            session.setParagraphProps(storyId, para.blockId, {
              indentLeft: nextIndent,
            });
          }
        }
      });
    },
    [activeStoryId, disabled, session],
  );

  const handleInsertBreak = useCallback(
    (kind: "page" | "column" | "line") => {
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
            { forReplacement: true },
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
        nextOff =
          kind === "line"
            ? session.insertText(
                storyId,
                targetBlockId,
                insertOffset,
                "\n",
                typingAttrs,
              )
            : session.insertBreak(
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
    },
    [activeStoryId, disabled, session],
  );

  const handleApplyTextColor = useCallback(
    (color: WordTextColor) => {
      applyCharPatch({ color });
      closePopupAndFocus();
    },
    [applyCharPatch, closePopupAndFocus],
  );

  const handleApplyCustomHex = useCallback(() => {
    const parsed = parseRgbHex(customHexInput);
    if (!parsed) return;
    setCustomHexInput("");
    handleApplyTextColor({ Rgb: parsed });
  }, [customHexInput, handleApplyTextColor]);

  const handleApplyHighlight = useCallback(
    (id: WordHighlightId) => {
      applyCharPatch({ highlight: id });
      closePopupAndFocus();
    },
    [applyCharPatch, closePopupAndFocus],
  );

  const handleApplyShading = useCallback(
    (rgb: WordRgbTuple | null) => {
      applyParaPatch({
        shading: rgb ? [rgb[0], rgb[1], rgb[2]] : null,
      });
      closePopupAndFocus();
    },
    [applyParaPatch, closePopupAndFocus],
  );

  const handleApplyBorder = useCallback(
    (kind: BorderPresetKind) => {
      applyParaPatch({ borders: buildBorderPreset(kind) });
      closePopupAndFocus();
    },
    [applyParaPatch, closePopupAndFocus],
  );

  const handleApplyProofingLang = useCallback(
    (langCode: string | null) => {
      if (langCode === null) {
        applyCharPatch({ noProof: true });
        return;
      }
      const safe = sanitizeWordBcp47Lang(langCode);
      if (!safe) return;
      applyCharPatch({ lang: safe, noProof: false });
    },
    [applyCharPatch],
  );

  const underlineLabels = useMemo<Record<WordUnderlineStyle, string>>(
    () => ({
      none: t["com.myoxus.word-doc.ribbon.underline.none"](),
      single: t["com.myoxus.word-doc.ribbon.underline.single"](),
      words: t["com.myoxus.word-doc.ribbon.underline.words"](),
      double: t["com.myoxus.word-doc.ribbon.underline.double"](),
      thick: t["com.myoxus.word-doc.ribbon.underline.thick"](),
      dotted: t["com.myoxus.word-doc.ribbon.underline.dotted"](),
      dash: t["com.myoxus.word-doc.ribbon.underline.dash"](),
      dotDash: t["com.myoxus.word-doc.ribbon.underline.dot-dash"](),
      dotDotDash: t["com.myoxus.word-doc.ribbon.underline.dot-dot-dash"](),
      wave: t["com.myoxus.word-doc.ribbon.underline.wave"](),
      doubleWave: t["com.myoxus.word-doc.ribbon.underline.double-wave"](),
    }),
    [t],
  );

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

  const highlightLabels = useMemo<Record<WordHighlightId, string>>(
    () => ({
      none: t["com.myoxus.word-doc.highlight.none"](),
      yellow: t["com.myoxus.word-doc.highlight.yellow"](),
      brightGreen: t["com.myoxus.word-doc.highlight.bright-green"](),
      turquoise: t["com.myoxus.word-doc.highlight.turquoise"](),
      pink: t["com.myoxus.word-doc.highlight.pink"](),
      blue: t["com.myoxus.word-doc.highlight.blue"](),
      red: t["com.myoxus.word-doc.highlight.red"](),
      darkBlue: t["com.myoxus.word-doc.highlight.dark-blue"](),
      teal: t["com.myoxus.word-doc.highlight.teal"](),
      green: t["com.myoxus.word-doc.highlight.green"](),
      violet: t["com.myoxus.word-doc.highlight.violet"](),
      darkRed: t["com.myoxus.word-doc.highlight.dark-red"](),
      darkYellow: t["com.myoxus.word-doc.highlight.dark-yellow"](),
      gray50: t["com.myoxus.word-doc.highlight.gray50"](),
      gray25: t["com.myoxus.word-doc.highlight.gray25"](),
      black: t["com.myoxus.word-doc.highlight.black"](),
      white: t["com.myoxus.word-doc.highlight.white"](),
    }),
    [t],
  );

  const themeSwatchRows = useMemo(() => {
    const baseRow = DEFAULT_WORD_THEME_COLORS.map((entry) => ({
      key: `base-${entry.slot}`,
      label: themeSlotLabels[entry.slot],
      hex: entry.hex,
      rgb: entry.rgb,
    }));
    const tintRows = WORD_THEME_TINT_SHADE_STEPS.map((factor, rowIdx) =>
      DEFAULT_WORD_THEME_COLORS.map((entry) => {
        const rgb = applyWordColorTintShade(entry.rgb, factor);
        return {
          key: `t-${rowIdx}-${entry.slot}`,
          label: `${themeSlotLabels[entry.slot]} (${rgbToHex(rgb)})`,
          hex: rgbToHex(rgb),
          rgb,
        };
      }),
    );
    return [baseRow, ...tintRows];
  }, [themeSlotLabels]);

  const shadingSwatches = useMemo(
    () =>
      DEFAULT_WORD_THEME_COLORS.map((entry) => {
        const rgb = applyWordColorTintShade(entry.rgb, 0.78);
        return {
          key: `shade-${entry.slot}`,
          label: themeSlotLabels[entry.slot],
          hex: rgbToHex(rgb),
          rgb,
        };
      }),
    [themeSlotLabels],
  );

  const currentColorCss =
    resolveWordTextColorCss(activeChar?.color) ?? undefined;
  const currentHighlightCss = activeChar?.highlight
    ? rgbToHex(activeChar.highlight)
    : undefined;
  const isUnderlineActive = Boolean(
    activeChar?.underline && activeChar.underline !== "none",
  );
  const currentBidi = Boolean(activePara?.bidi);
  const logicalAlign = activePara?.align ?? "left";
  const currentVisualAlign: WordDocAlign =
    logicalAlign === "distribute"
      ? "justify"
      : currentBidi && logicalAlign === "left"
        ? "right"
        : currentBidi && logicalAlign === "right"
          ? "left"
          : logicalAlign;

  const hasSpaceBefore =
    (activePara?.spaceBefore ?? 0) > 0 ||
    Boolean(firstSelectedPara?.props?.spaceBeforeAuto);
  const hasSpaceAfter =
    (activePara?.spaceAfter ?? 0) > 0 ||
    Boolean(firstSelectedPara?.props?.spaceAfterAuto);

  return (
    <ToolbarRibbonRow band="primary" data-testid="word-doc-ribbon-home">
      <ToolbarScrollGroup>
        {/* Group 1: Undo & Clipboard (+ pre-wired Wave 3 Format Painter slot) */}
        <ToolbarRibbonGroup label={t["com.myoxus.workbook.group-clipboard"]()}>
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <IconButton
                size="xs"
                variant="plain"
                disabled={disabled || !session.canUndo()}
                aria-label={t["com.myoxus.keyboardShortcuts.undo"]()}
                tooltip={t["com.myoxus.keyboardShortcuts.undo"]()}
                data-testid="word-doc-ribbon-undo"
                onMouseDown={keepEditorFocus}
                onClick={() => session.undo()}
              >
                <UndoIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant="plain"
                disabled={disabled || !session.canRedo()}
                aria-label={t["com.myoxus.keyboardShortcuts.redo"]()}
                tooltip={t["com.myoxus.keyboardShortcuts.redo"]()}
                data-testid="word-doc-ribbon-redo"
                onMouseDown={keepEditorFocus}
                onClick={() => session.redo()}
              >
                <RedoIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.context-menu.paste"]()}
                tooltip={t["com.myoxus.context-menu.paste"]()}
                data-testid="word-doc-ribbon-paste"
                onMouseDown={keepEditorFocus}
                onClick={onClipboardPaste}
              >
                <PasteIcon />
              </IconButton>
            </Group>
            <Group gap="2xs" wrap="nowrap">
              <IconButton
                size="xs"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.context-menu.cut"]()}
                tooltip={t["com.myoxus.context-menu.cut"]()}
                data-testid="word-doc-ribbon-cut"
                onMouseDown={keepEditorFocus}
                onClick={onClipboardCut}
              >
                <ScissorsIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant="plain"
                aria-label={t["Copy"]()}
                tooltip={t["Copy"]()}
                data-testid="word-doc-ribbon-copy"
                onMouseDown={keepEditorFocus}
                onClick={onClipboardCopy}
              >
                <CopyIcon />
              </IconButton>
              <WordDocFormatPainterSlot
                session={session}
                activeStoryId={activeStoryId}
                readonly={disabled}
              />
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        {/* Group 2: Font */}
        <ToolbarRibbonGroup label={t["com.myoxus.editor.toolbar.font"]()}>
          <Stack gap="2xs">
            {/* Row 1: Font family, Size, Step +/-, Case toggle, Clear formatting */}
            <Group gap="2xs" wrap="nowrap">
              <Menu
                rootOptions={makeMenuRootOptions("font")}
                items={
                  <MenuScrollableSection>
                    <MenuItem
                      checked={!currentFont}
                      onSelect={() => handleSelectFont(null)}
                    >
                      {defaultFontLabel}
                    </MenuItem>
                    {importedFontName ? (
                      <>
                        <MenuSeparator />
                        <MenuSectionLabel>
                          {t["com.myoxus.word-doc.ribbon.imported-font"]()}
                        </MenuSectionLabel>
                        <MenuItem
                          checked
                          onSelect={() => handleSelectFont(importedFontName)}
                        >
                          <Group gap="xs" wrap="nowrap">
                            <span>{importedFontName}</span>
                            <Badge tone="info">
                              {t["com.myoxus.word-doc.ribbon.imported-badge"]()}
                            </Badge>
                          </Group>
                        </MenuItem>
                      </>
                    ) : null}
                    {serverFonts.length > 0 ? <MenuSeparator /> : null}
                    {serverFonts.map((family) => (
                      <MenuItem
                        key={family}
                        checked={matchedServerFont === family}
                        onSelect={() => handleSelectFont(family)}
                      >
                        {family}
                      </MenuItem>
                    ))}
                  </MenuScrollableSection>
                }
              >
                <ToolbarRibbonSelect
                  width="8.25rem"
                  disabled={disabled}
                  aria-label={`${t["com.myoxus.editor.toolbar.font"]()} · ${fontLabel}`}
                  tooltip={
                    importedFontName
                      ? t["com.myoxus.word-doc.ribbon.imported-font-tooltip"]({
                          font: importedFontName,
                        })
                      : t["com.myoxus.editor.toolbar.font"]()
                  }
                  tooltipOptions={{
                    opened: openPopup === "font" ? false : undefined,
                  }}
                  data-imported-font={importedFontName ? "true" : undefined}
                  data-testid="word-doc-ribbon-font-family"
                  onMouseDown={keepEditorFocus}
                >
                  {importedFontName ? `${fontLabel} *` : fontLabel}
                </ToolbarRibbonSelect>
              </Menu>

              <Menu
                rootOptions={makeMenuRootOptions("size")}
                items={
                  <MenuScrollableSection>
                    {WORD_FONT_SIZE_PRESETS_PT.map((pt) => (
                      <MenuItem
                        key={pt}
                        checked={Math.abs(currentSizePt - pt) < 0.05}
                        onSelect={() => handleSelectSize(pt)}
                      >
                        {`${numberFormatter.format(pt)} pt`}
                      </MenuItem>
                    ))}
                  </MenuScrollableSection>
                }
              >
                <ToolbarRibbonSelect
                  width="3.4rem"
                  disabled={disabled}
                  aria-label={`${t["com.myoxus.editor.toolbar.font-size"]()} · ${formattedCurrentSize} pt`}
                  tooltip={t["com.myoxus.editor.toolbar.font-size"]()}
                  tooltipOptions={{
                    opened: openPopup === "size" ? false : undefined,
                  }}
                  data-testid="word-doc-ribbon-font-size"
                  onMouseDown={keepEditorFocus}
                >
                  {formattedCurrentSize}
                </ToolbarRibbonSelect>
              </Menu>

              <IconButton
                size="xs"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.workbook.increase-font-size"]()}
                tooltip={t["com.myoxus.workbook.increase-font-size"]()}
                data-testid="word-doc-ribbon-font-inc"
                onMouseDown={keepEditorFocus}
                onClick={() => handleStepSize(1)}
              >
                <PlusIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.workbook.decrease-font-size"]()}
                tooltip={t["com.myoxus.workbook.decrease-font-size"]()}
                data-testid="word-doc-ribbon-font-dec"
                onMouseDown={keepEditorFocus}
                onClick={() => handleStepSize(-1)}
              >
                <MinusIcon />
              </IconButton>

              <Menu
                rootOptions={makeMenuRootOptions("case")}
                items={
                  <>
                    <MenuItem
                      data-testid="word-doc-case-sentence"
                      onSelect={() => handleTransformCase("sentence")}
                    >
                      {t["com.myoxus.word-doc.ribbon.case.sentence"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="word-doc-case-lower"
                      onSelect={() => handleTransformCase("lower")}
                    >
                      {t["com.myoxus.word-doc.ribbon.case.lower"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="word-doc-case-upper"
                      onSelect={() => handleTransformCase("upper")}
                    >
                      {t["com.myoxus.word-doc.ribbon.case.upper"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="word-doc-case-capitalize"
                      onSelect={() => handleTransformCase("capitalize")}
                    >
                      {t["com.myoxus.word-doc.ribbon.case.capitalize"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="word-doc-case-toggle"
                      onSelect={() => handleTransformCase("toggle")}
                    >
                      {t["com.myoxus.word-doc.ribbon.case.toggle"]()}
                    </MenuItem>
                    <MenuSeparator />
                    <MenuItem
                      checked={Boolean(activeChar?.smallCaps)}
                      data-testid="word-doc-small-caps"
                      onSelect={() =>
                        applyCharPatch({
                          smallCaps: !activeChar?.smallCaps,
                          caps: false,
                        })
                      }
                    >
                      {t["com.myoxus.word-doc.ribbon.small-caps"]()}
                    </MenuItem>
                    <MenuItem
                      checked={Boolean(activeChar?.caps)}
                      data-testid="word-doc-all-caps"
                      onSelect={() =>
                        applyCharPatch({
                          caps: !activeChar?.caps,
                          smallCaps: false,
                        })
                      }
                    >
                      {t["com.myoxus.word-doc.ribbon.all-caps"]()}
                    </MenuItem>
                  </>
                }
              >
                <IconButton
                  size="xs"
                  variant={
                    activeChar?.caps || activeChar?.smallCaps ? "soft" : "plain"
                  }
                  disabled={disabled}
                  aria-label={t["com.myoxus.word-doc.ribbon.change-case"]()}
                  tooltip={t["com.myoxus.word-doc.ribbon.change-case"]()}
                  tooltipOptions={{
                    opened: openPopup === "case" ? false : undefined,
                  }}
                  data-testid="word-doc-ribbon-case"
                  onMouseDown={keepEditorFocus}
                >
                  <TextTypeIcon />
                </IconButton>
              </Menu>

              <IconButton
                size="xs"
                variant="plain"
                disabled={disabled}
                aria-label={t[
                  "com.myoxus.presentation.toolbar.clear-formatting"
                ]()}
                tooltip={t[
                  "com.myoxus.presentation.toolbar.clear-formatting"
                ]()}
                data-testid="word-doc-ribbon-clear-format"
                onMouseDown={keepEditorFocus}
                onClick={handleClearFormatting}
              >
                <EraserIcon />
              </IconButton>
            </Group>

            {/* Row 2: B, I, U (11 styles), Strike, Sub, Sup, Font Color, Highlight */}
            <Group gap="2xs" wrap="nowrap">
              <IconButton
                size="xs"
                variant={activeChar?.bold ? "soft" : "plain"}
                aria-pressed={Boolean(activeChar?.bold)}
                disabled={disabled}
                aria-label={t["Bold"]()}
                tooltip={t["Bold"]()}
                data-testid="word-doc-ribbon-bold"
                onMouseDown={keepEditorFocus}
                onClick={() => applyCharPatch({ bold: !activeChar?.bold })}
              >
                <BoldIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant={activeChar?.italic ? "soft" : "plain"}
                aria-pressed={Boolean(activeChar?.italic)}
                disabled={disabled}
                aria-label={t["com.myoxus.keyboardShortcuts.italic"]()}
                tooltip={t["com.myoxus.keyboardShortcuts.italic"]()}
                data-testid="word-doc-ribbon-italic"
                onMouseDown={keepEditorFocus}
                onClick={() => applyCharPatch({ italic: !activeChar?.italic })}
              >
                <ItalicIcon />
              </IconButton>

              <Menu
                rootOptions={makeMenuRootOptions("underline")}
                items={
                  <MenuScrollableSection>
                    {WORD_UNDERLINE_STYLES.map((entry) => (
                      <MenuItem
                        key={entry.id}
                        checked={(activeChar?.underline ?? "none") === entry.id}
                        data-testid={`word-doc-underline-${entry.id}`}
                        onSelect={() => applyCharPatch({ underline: entry.id })}
                      >
                        {underlineLabels[entry.id]}
                      </MenuItem>
                    ))}
                  </MenuScrollableSection>
                }
              >
                <IconButton
                  size="xs"
                  variant={isUnderlineActive ? "soft" : "plain"}
                  disabled={disabled}
                  aria-label={t["com.myoxus.keyboardShortcuts.underline"]()}
                  tooltip={t["com.myoxus.keyboardShortcuts.underline"]()}
                  tooltipOptions={{
                    opened: openPopup === "underline" ? false : undefined,
                  }}
                  data-testid="word-doc-ribbon-underline"
                  onMouseDown={keepEditorFocus}
                >
                  <UnderLineIcon />
                </IconButton>
              </Menu>

              <IconButton
                size="xs"
                variant={activeChar?.strike ? "soft" : "plain"}
                aria-pressed={Boolean(activeChar?.strike)}
                disabled={disabled}
                aria-label={t["com.myoxus.keyboardShortcuts.strikethrough"]()}
                tooltip={t["com.myoxus.keyboardShortcuts.strikethrough"]()}
                data-testid="word-doc-ribbon-strike"
                onMouseDown={keepEditorFocus}
                onClick={() => applyCharPatch({ strike: !activeChar?.strike })}
              >
                <StrikeThroughIcon />
              </IconButton>

              <Button
                size="compact"
                variant={
                  activeChar?.vertAlign === "subscript" ? "secondary" : "plain"
                }
                aria-pressed={activeChar?.vertAlign === "subscript"}
                disabled={disabled}
                aria-label={`${t["com.myoxus.word-doc.ribbon.subscript"]()} · x2`}
                tooltip={t["com.myoxus.word-doc.ribbon.subscript"]()}
                data-testid="word-doc-ribbon-subscript"
                onMouseDown={keepEditorFocus}
                onClick={() =>
                  applyCharPatch({
                    vertAlign:
                      activeChar?.vertAlign === "subscript"
                        ? "baseline"
                        : "subscript",
                  })
                }
              >
                <span>
                  x<sub>2</sub>
                </span>
              </Button>
              <Button
                size="compact"
                variant={
                  activeChar?.vertAlign === "superscript"
                    ? "secondary"
                    : "plain"
                }
                aria-pressed={activeChar?.vertAlign === "superscript"}
                disabled={disabled}
                aria-label={`${t["com.myoxus.word-doc.ribbon.superscript"]()} · x2`}
                tooltip={t["com.myoxus.word-doc.ribbon.superscript"]()}
                data-testid="word-doc-ribbon-superscript"
                onMouseDown={keepEditorFocus}
                onClick={() =>
                  applyCharPatch({
                    vertAlign:
                      activeChar?.vertAlign === "superscript"
                        ? "baseline"
                        : "superscript",
                  })
                }
              >
                <span>
                  x<sup>2</sup>
                </span>
              </Button>

              {/* Font Color Picker (Controlled Popover dialog — WCAG 2.1 AA compliant) */}
              <Popover
                opened={openPopup === "color"}
                onChange={(open) => {
                  setOpenPopup(open ? "color" : null);
                  if (!open) restoreFocusSoon();
                }}
                position="bottom-start"
                floatingStrategy="fixed"
                returnFocus={false}
              >
                <PopoverTarget>
                  <IconButton
                    size="xs"
                    variant="plain"
                    disabled={disabled}
                    aria-label={t["com.myoxus.editor.toolbar.text-color"]()}
                    tooltip={t["com.myoxus.editor.toolbar.text-color"]()}
                    tooltipOptions={{
                      opened: openPopup === "color" ? false : undefined,
                    }}
                    data-testid="word-doc-ribbon-font-color"
                    onMouseDown={keepEditorFocus}
                    onClick={() => {
                      if (openPopup === "color") closePopupAndFocus();
                      else setOpenPopup("color");
                    }}
                  >
                    <span
                      className="word-doc-swatch-indicator-icon"
                      style={
                        { "--word-swatch-bg": currentColorCss } as CssVarsStyle
                      }
                    >
                      <TextColorIcon />
                    </span>
                  </IconButton>
                </PopoverTarget>
                <PopoverContent
                  role="dialog"
                  aria-label={t["com.myoxus.editor.toolbar.text-color"]()}
                >
                  <Stack gap="xs" p="xs" data-testid="word-doc-font-color-menu">
                    <Button
                      size="compact"
                      variant="plain"
                      onMouseDown={keepEditorFocus}
                      onClick={() => handleApplyTextColor("Auto")}
                    >
                      {t["com.myoxus.word-doc.ribbon.color-auto"]()}
                    </Button>
                    <div className="word-doc-color-matrix">
                      {themeSwatchRows.map((row, rowIdx) => (
                        <div key={rowIdx} className="word-doc-color-row">
                          {row.map((swatch) => (
                            <button
                              key={swatch.key}
                              type="button"
                              className="word-doc-color-swatch"
                              style={
                                {
                                  "--word-swatch-bg": swatch.hex,
                                } as CssVarsStyle
                              }
                              aria-label={swatch.label}
                              title={swatch.label}
                              onMouseDown={keepEditorFocus}
                              onClick={() =>
                                handleApplyTextColor({
                                  Rgb: [
                                    swatch.rgb[0],
                                    swatch.rgb[1],
                                    swatch.rgb[2],
                                  ],
                                })
                              }
                            />
                          ))}
                        </div>
                      ))}
                    </div>
                    <Group gap="2xs" wrap="nowrap">
                      <Input
                        size="default"
                        placeholder="#1E40AF"
                        value={customHexInput}
                        aria-label={t[
                          "com.myoxus.word-doc.ribbon.custom-rgb"
                        ]()}
                        onChange={setCustomHexInput}
                        onEnter={handleApplyCustomHex}
                      />
                      <Button
                        size="compact"
                        variant="secondary"
                        disabled={!parseRgbHex(customHexInput)}
                        onClick={handleApplyCustomHex}
                      >
                        {t["Save"]()}
                      </Button>
                    </Group>
                  </Stack>
                </PopoverContent>
              </Popover>

              {/* 16 OOXML Highlights (Controlled Popover dialog — WCAG 2.1 AA compliant) */}
              <Popover
                opened={openPopup === "highlight"}
                onChange={(open) => {
                  setOpenPopup(open ? "highlight" : null);
                  if (!open) restoreFocusSoon();
                }}
                position="bottom-start"
                floatingStrategy="fixed"
                returnFocus={false}
              >
                <PopoverTarget>
                  <IconButton
                    size="xs"
                    variant={currentHighlightCss ? "soft" : "plain"}
                    disabled={disabled}
                    aria-label={t["com.myoxus.editor.highlight"]()}
                    tooltip={t["com.myoxus.editor.highlight"]()}
                    tooltipOptions={{
                      opened: openPopup === "highlight" ? false : undefined,
                    }}
                    data-testid="word-doc-ribbon-highlight"
                    onMouseDown={keepEditorFocus}
                    onClick={() => {
                      if (openPopup === "highlight") closePopupAndFocus();
                      else setOpenPopup("highlight");
                    }}
                  >
                    <span
                      className="word-doc-swatch-indicator-icon"
                      style={
                        {
                          "--word-swatch-bg": currentHighlightCss,
                        } as CssVarsStyle
                      }
                    >
                      <HighLightLinearIcon />
                    </span>
                  </IconButton>
                </PopoverTarget>
                <PopoverContent
                  role="dialog"
                  aria-label={t["com.myoxus.editor.highlight"]()}
                >
                  <Stack gap="xs" p="xs" data-testid="word-doc-highlight-menu">
                    <div className="word-doc-highlight-grid">
                      {WORD_HIGHLIGHT_PALETTE.map((entry) => {
                        const label = highlightLabels[entry.id];
                        return (
                          <button
                            key={entry.id}
                            type="button"
                            className="word-doc-color-swatch"
                            data-none={entry.id === "none" ? "true" : undefined}
                            style={
                              { "--word-swatch-bg": entry.hex } as CssVarsStyle
                            }
                            aria-label={label}
                            title={label}
                            data-testid={`word-doc-highlight-${entry.id}`}
                            onMouseDown={keepEditorFocus}
                            onClick={() => handleApplyHighlight(entry.id)}
                          />
                        );
                      })}
                    </div>
                  </Stack>
                </PopoverContent>
              </Popover>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        {/* Group 3: Paragraph */}
        <ToolbarRibbonGroup
          label={t["com.myoxus.word-doc.ribbon.group.paragraph"]()}
        >
          <Stack gap="2xs">
            {/* Row 1: Lists, Indent/Outdent, LTR/RTL, Pilcrow */}
            <Group gap="2xs" wrap="nowrap">
              <IconButton
                size="xs"
                variant={active.listKind === "bullet" ? "soft" : "plain"}
                aria-pressed={active.listKind === "bullet"}
                disabled={disabled}
                aria-label={t["com.myoxus.editor.slash.bulleted-list"]()}
                tooltip={t["com.myoxus.editor.slash.bulleted-list"]()}
                data-testid="word-doc-ribbon-bullet-list"
                onMouseDown={keepEditorFocus}
                onClick={() => handleToggleList("bullet")}
              >
                <BulletedListIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant={active.listKind === "decimal" ? "soft" : "plain"}
                aria-pressed={active.listKind === "decimal"}
                disabled={disabled}
                aria-label={t["com.myoxus.editor.slash.numbered-list"]()}
                tooltip={t["com.myoxus.editor.slash.numbered-list"]()}
                data-testid="word-doc-ribbon-numbered-list"
                onMouseDown={keepEditorFocus}
                onClick={() => handleToggleList("decimal")}
              >
                <NumberedListIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.word-doc.ribbon.decrease-indent"]()}
                tooltip={t["com.myoxus.word-doc.ribbon.decrease-indent"]()}
                data-testid="word-doc-ribbon-outdent"
                onMouseDown={keepEditorFocus}
                onClick={() => handleStepIndent(-1)}
              >
                <ArrowLeftSmallIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.keyboardShortcuts.increaseIndent"]()}
                tooltip={t["com.myoxus.keyboardShortcuts.increaseIndent"]()}
                data-testid="word-doc-ribbon-indent"
                onMouseDown={keepEditorFocus}
                onClick={() => handleStepIndent(1)}
              >
                <ArrowRightSmallIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant={currentBidi ? "soft" : "plain"}
                aria-pressed={currentBidi}
                disabled={disabled}
                aria-label={t["com.myoxus.word-doc.ribbon.toggle-rtl"]()}
                tooltip={t["com.myoxus.word-doc.ribbon.toggle-rtl"]()}
                data-testid="word-doc-ribbon-rtl"
                onMouseDown={keepEditorFocus}
                onClick={() => applyParaPatch({ bidi: !currentBidi })}
              >
                <DirectionPanelIcon />
              </IconButton>
              <Button
                size="compact"
                variant={showFormattingMarks ? "secondary" : "plain"}
                aria-pressed={showFormattingMarks}
                aria-label={t["com.myoxus.word-doc.ribbon.formatting-marks"]()}
                tooltip={t["com.myoxus.word-doc.ribbon.formatting-marks"]()}
                data-testid="word-doc-ribbon-pilcrow"
                onMouseDown={keepEditorFocus}
                onClick={onToggleFormattingMarks}
              >
                {"\u00B6"}
              </Button>
            </Group>

            {/* Row 2: Align L/C/R/J, Spacing + Tabs dialog, Shading/Borders, Breaks */}
            <Group gap="2xs" wrap="nowrap">
              <IconButton
                size="xs"
                variant={currentVisualAlign === "left" ? "soft" : "plain"}
                aria-pressed={currentVisualAlign === "left"}
                disabled={disabled}
                aria-label={t["com.myoxus.editor.toolbar.align-left"]()}
                tooltip={t["com.myoxus.editor.toolbar.align-left"]()}
                data-testid="word-doc-ribbon-align-left"
                onMouseDown={keepEditorFocus}
                onClick={() => applyVisualAlign("left")}
              >
                <TextAlignLeftIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant={currentVisualAlign === "center" ? "soft" : "plain"}
                aria-pressed={currentVisualAlign === "center"}
                disabled={disabled}
                aria-label={t["com.myoxus.editor.toolbar.align-center"]()}
                tooltip={t["com.myoxus.editor.toolbar.align-center"]()}
                data-testid="word-doc-ribbon-align-center"
                onMouseDown={keepEditorFocus}
                onClick={() => applyVisualAlign("center")}
              >
                <TextAlignCenterIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant={currentVisualAlign === "right" ? "soft" : "plain"}
                aria-pressed={currentVisualAlign === "right"}
                disabled={disabled}
                aria-label={t["com.myoxus.editor.toolbar.align-right"]()}
                tooltip={t["com.myoxus.editor.toolbar.align-right"]()}
                data-testid="word-doc-ribbon-align-right"
                onMouseDown={keepEditorFocus}
                onClick={() => applyVisualAlign("right")}
              >
                <TextAlignRightIcon />
              </IconButton>
              <IconButton
                size="xs"
                variant={currentVisualAlign === "justify" ? "soft" : "plain"}
                aria-pressed={currentVisualAlign === "justify"}
                disabled={disabled}
                aria-label={t["com.myoxus.word-doc.ribbon.align-justify"]()}
                tooltip={t["com.myoxus.word-doc.ribbon.align-justify"]()}
                data-testid="word-doc-ribbon-align-justify"
                onMouseDown={keepEditorFocus}
                onClick={() => applyVisualAlign("justify")}
              >
                <AlignJustifyIcon />
              </IconButton>

              {/* Line Spacing + Paragraph Spacing + Tabs Dialog */}
              <Menu
                rootOptions={makeMenuRootOptions("spacing", openingModalRef)}
                items={
                  <>
                    <MenuSectionLabel>
                      {t["com.myoxus.word-doc.ribbon.line-spacing"]()}
                    </MenuSectionLabel>
                    {LINE_SPACING_PRESETS.map((mult) => (
                      <MenuItem
                        key={mult}
                        checked={
                          activePara?.lineSpacing.rule === "multiple" &&
                          Math.abs(activePara.lineSpacing.value - mult) < 0.02
                        }
                        onSelect={() =>
                          applyParaPatch({
                            lineSpacing: { rule: "multiple", value: mult },
                          })
                        }
                      >
                        {`${numberFormatter.format(mult)}×`}
                      </MenuItem>
                    ))}
                    <MenuSeparator />
                    <MenuItem
                      onSelect={() =>
                        applyParaPatch({
                          spaceBefore: hasSpaceBefore ? 0 : 12,
                          spaceBeforeAuto: false,
                        })
                      }
                    >
                      {hasSpaceBefore
                        ? t["com.myoxus.word-doc.ribbon.remove-space-before"]()
                        : t["com.myoxus.word-doc.ribbon.add-space-before"]()}
                    </MenuItem>
                    <MenuItem
                      onSelect={() =>
                        applyParaPatch({
                          spaceAfter: hasSpaceAfter ? 0 : 8,
                          spaceAfterAuto: false,
                        })
                      }
                    >
                      {hasSpaceAfter
                        ? t["com.myoxus.word-doc.ribbon.remove-space-after"]()
                        : t["com.myoxus.word-doc.ribbon.add-space-after"]()}
                    </MenuItem>
                    <MenuSeparator />
                    <MenuItem
                      data-testid="word-doc-ribbon-open-tabs"
                      onSelect={() => {
                        openingModalRef.current = true;
                        onOpenTabsDialog();
                      }}
                    >
                      {t["com.myoxus.word-doc.tabs.menu-item"]()}
                    </MenuItem>
                  </>
                }
              >
                <IconButton
                  size="xs"
                  variant="plain"
                  disabled={disabled}
                  aria-label={t[
                    "com.myoxus.word-doc.ribbon.spacing-and-tabs"
                  ]()}
                  tooltip={t["com.myoxus.word-doc.ribbon.spacing-and-tabs"]()}
                  tooltipOptions={{
                    opened: openPopup === "spacing" ? false : undefined,
                  }}
                  data-testid="word-doc-ribbon-spacing"
                  onMouseDown={keepEditorFocus}
                >
                  <LineStyleIcon />
                </IconButton>
              </Menu>

              {/* Paragraph Shading & Borders (Controlled Popover dialog) */}
              <Popover
                opened={openPopup === "borders"}
                onChange={(open) => {
                  setOpenPopup(open ? "borders" : null);
                  if (!open) restoreFocusSoon();
                }}
                position="bottom-start"
                floatingStrategy="fixed"
                returnFocus={false}
              >
                <PopoverTarget>
                  <IconButton
                    size="xs"
                    variant={
                      activePara?.shading || activePara?.borders
                        ? "soft"
                        : "plain"
                    }
                    disabled={disabled}
                    aria-label={t[
                      "com.myoxus.word-doc.ribbon.borders-shading"
                    ]()}
                    tooltip={t["com.myoxus.word-doc.ribbon.borders-shading"]()}
                    tooltipOptions={{
                      opened: openPopup === "borders" ? false : undefined,
                    }}
                    data-testid="word-doc-ribbon-borders-shading"
                    onMouseDown={keepEditorFocus}
                    onClick={() => {
                      if (openPopup === "borders") closePopupAndFocus();
                      else setOpenPopup("borders");
                    }}
                  >
                    <TextBackgroundDuotoneIcon />
                  </IconButton>
                </PopoverTarget>
                <PopoverContent
                  role="dialog"
                  aria-label={t["com.myoxus.word-doc.ribbon.borders-shading"]()}
                >
                  <Stack gap="xs" p="xs" data-testid="word-doc-borders-menu">
                    <MyoxusText typographySlot="caption" tone="secondary">
                      {t["com.myoxus.word-doc.ribbon.shading"]()}
                    </MyoxusText>
                    <div className="word-doc-color-row">
                      {shadingSwatches.map((swatch) => (
                        <button
                          key={swatch.key}
                          type="button"
                          className="word-doc-color-swatch"
                          style={
                            { "--word-swatch-bg": swatch.hex } as CssVarsStyle
                          }
                          aria-label={swatch.label}
                          title={swatch.label}
                          onMouseDown={keepEditorFocus}
                          onClick={() => handleApplyShading(swatch.rgb)}
                        />
                      ))}
                    </div>
                    <Button
                      size="compact"
                      variant="plain"
                      onMouseDown={keepEditorFocus}
                      onClick={() => handleApplyShading(null)}
                    >
                      {t["com.myoxus.word-doc.ribbon.no-shading"]()}
                    </Button>
                    <Divider />
                    <Stack gap="2xs">
                      <Button
                        size="compact"
                        variant="plain"
                        onMouseDown={keepEditorFocus}
                        onClick={() => handleApplyBorder("bottom")}
                      >
                        {t["com.myoxus.workbook.border-bottom"]()}
                      </Button>
                      <Button
                        size="compact"
                        variant="plain"
                        onMouseDown={keepEditorFocus}
                        onClick={() => handleApplyBorder("top")}
                      >
                        {t["com.myoxus.workbook.border-top"]()}
                      </Button>
                      <Button
                        size="compact"
                        variant="plain"
                        onMouseDown={keepEditorFocus}
                        onClick={() => handleApplyBorder("left")}
                      >
                        {t["com.myoxus.workbook.border-left"]()}
                      </Button>
                      <Button
                        size="compact"
                        variant="plain"
                        onMouseDown={keepEditorFocus}
                        onClick={() => handleApplyBorder("right")}
                      >
                        {t["com.myoxus.workbook.border-right"]()}
                      </Button>
                      <Button
                        size="compact"
                        variant="plain"
                        onMouseDown={keepEditorFocus}
                        onClick={() => handleApplyBorder("outside")}
                      >
                        {t["com.myoxus.workbook.border-outside"]()}
                      </Button>
                      <Button
                        size="compact"
                        variant="plain"
                        onMouseDown={keepEditorFocus}
                        onClick={() => handleApplyBorder("none")}
                      >
                        {t["com.myoxus.workbook.border-none"]()}
                      </Button>
                    </Stack>
                  </Stack>
                </PopoverContent>
              </Popover>

              {/* Break controls */}
              <Menu
                rootOptions={makeMenuRootOptions("breaks")}
                items={
                  <>
                    <MenuItem
                      data-testid="word-doc-break-page"
                      onSelect={() => handleInsertBreak("page")}
                    >
                      {t["com.myoxus.word-doc.canvas.page-break"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="word-doc-break-column"
                      onSelect={() => handleInsertBreak("column")}
                    >
                      {t["com.myoxus.word-doc.canvas.column-break"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="word-doc-break-line"
                      onSelect={() => handleInsertBreak("line")}
                    >
                      {t["com.myoxus.word-doc.ribbon.line-break"]()}
                    </MenuItem>
                  </>
                }
              >
                <ToolbarRibbonSelect
                  width="4.8rem"
                  disabled={disabled}
                  aria-label={t["com.myoxus.word-doc.ribbon.breaks"]()}
                  tooltip={t["com.myoxus.word-doc.ribbon.breaks"]()}
                  tooltipOptions={{
                    opened: openPopup === "breaks" ? false : undefined,
                  }}
                  data-testid="word-doc-ribbon-breaks"
                  onMouseDown={keepEditorFocus}
                >
                  {t["com.myoxus.word-doc.ribbon.breaks"]()}
                </ToolbarRibbonSelect>
              </Menu>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        {/* Group 4: Pre-wired Wave 3 Styles Gallery slot */}
        <WordDocStyleGallerySlot
          session={session}
          activeStoryId={activeStoryId}
          readonly={disabled}
          onOpenStylesInspector={onOpenStylesInspector}
        />

        {/* Group 5: Links & Proofing */}
        <ToolbarRibbonGroup
          label={t["com.myoxus.word-doc.ribbon.group.tools"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <IconButton
                size="xs"
                variant={activeChar?.link ? "soft" : "plain"}
                disabled={disabled}
                aria-label={t["com.myoxus.editor.keyboard.link"]()}
                tooltip={t["com.myoxus.editor.keyboard.link"]()}
                data-testid="word-doc-ribbon-link"
                onMouseDown={keepEditorFocus}
                onClick={(event) => onOpenLinkEditor(event.currentTarget)}
              >
                <LinkIcon />
              </IconButton>

              <Menu
                rootOptions={makeMenuRootOptions("lang")}
                items={
                  <>
                    <MenuSectionLabel>
                      {t["com.myoxus.word-doc.ribbon.proofing-lang"]()}
                    </MenuSectionLabel>
                    {PROOFING_LANGUAGES.map((entry) => (
                      <MenuItem
                        key={entry.code}
                        checked={
                          !activeChar?.noProof &&
                          activeChar?.lang === entry.code
                        }
                        onSelect={() => handleApplyProofingLang(entry.code)}
                      >
                        {entry.label}
                      </MenuItem>
                    ))}
                    <MenuSeparator />
                    <MenuItem
                      checked={Boolean(activeChar?.noProof)}
                      onSelect={() => handleApplyProofingLang(null)}
                    >
                      {t["com.myoxus.word-doc.ribbon.no-proofing"]()}
                    </MenuItem>
                  </>
                }
              >
                <IconButton
                  size="xs"
                  variant={activeChar?.noProof ? "soft" : "plain"}
                  disabled={disabled}
                  aria-label={t["com.myoxus.word-doc.ribbon.proofing-lang"]()}
                  tooltip={t["com.myoxus.word-doc.ribbon.proofing-lang"]()}
                  tooltipOptions={{
                    opened: openPopup === "lang" ? false : undefined,
                  }}
                  data-testid="word-doc-ribbon-lang"
                  onMouseDown={keepEditorFocus}
                >
                  <GlobeIcon />
                </IconButton>
              </Menu>
            </Group>
            <Group gap="2xs" wrap="nowrap">
              <Button
                size="compact"
                variant="plain"
                disabled={disabled}
                data-testid="word-doc-ribbon-tabs-button"
                onMouseDown={keepEditorFocus}
                onClick={onOpenTabsDialog}
              >
                {t["com.myoxus.word-doc.tabs.short-label"]()}
              </Button>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>
      </ToolbarScrollGroup>
    </ToolbarRibbonRow>
  );
}
