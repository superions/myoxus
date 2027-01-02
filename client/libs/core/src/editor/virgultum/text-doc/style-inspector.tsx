// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  BoldIcon,
  DeleteIcon,
  EditIcon,
  EraserIcon,
  ItalicIcon,
  MoreHorizontalIcon,
  PlusIcon,
  ResetIcon,
  UnderLineIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Card,
  Checkbox,
  Divider,
  Group,
  IconButton,
  Input,
  Menu,
  MenuItem,
  MenuSeparator,
  Modal,
  MyoxusText,
  Select,
  SettingsNotice,
  Stack,
  useConfirmModal,
} from "@myoxus/ui-facade";
import {
  BODY_STORY_ID,
  DEFAULT_WORD_THEME_COLORS,
  rgbToHex,
  sanitizeWordFontName,
  type TextDocAlign,
  type TextDocCharProps,
  type TextDocLineSpacing,
  type TextDocParaProps,
  type TextDocSession,
  type WordRgbTuple,
  type WordTextColor,
  type WordThemeColorSlot,
  type WordUnderlineStyle,
} from "@virgultum/content/text-doc";
import {
  captureFormatPainterSnapshot,
  createCustomStyle,
  deleteCustomStyle,
  getTextDocStyleSheet,
  overlayCharProps,
  overlayParaProps,
  updateStyle,
  wouldCreateStyleCycle,
  type TextDocStyle,
  type TextDocStyleKind,
  type TextDocStyleSheet,
} from "@virgultum/content/text-doc/styles-ops";
import { TextUtils } from "@virgultum/editor/blocks/surface";
import {
  type CSSProperties,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

import {
  clearWordFormatting,
  inspectActiveWordFormatting,
  resolveWordSelection,
  subscribePendingTypingMarks,
} from "./selection-ops";
import {
  applyWordStyleToSelection,
  describeStylePreview,
  readActiveCharStyleId,
} from "./style-gallery-slot";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;
type StyleFilterKind = "all" | "paragraph" | "character";
type TriToggleState = "inherit" | "on" | "off";

const INHERIT_SENTINEL = "__inherit__";
const NONE_SENTINEL = "__none__";
const KEEP_ORIGINAL_SENTINEL = "__keep_original__";
const LINE_SPACING_PRESET_VALUES = [1, 1.15, 1.5, 2] as const;

interface StyleDraft {
  readonly mode: "create" | "edit";
  readonly styleId: string | null;
  readonly name: string;
  readonly kind: "paragraph" | "character";
  readonly basedOn: string;
  readonly next: string;
  readonly quick: boolean;
  readonly seedFromSelection: boolean;
  readonly font: string;
  readonly initialFont: string;
  readonly sizePt: string;
  readonly bold: TriToggleState;
  readonly italic: TriToggleState;
  readonly underline: TriToggleState;
  /** Preserve non-"single" underline styles (double/wave/dotted/...) unless explicitly changed. */
  readonly originalUnderline: WordUnderlineStyle | undefined;
  readonly underlineTouched: boolean;
  /** `undefined` = inherit from parent style; `"Auto"` or `{ Rgb }` = explicit override. */
  readonly color: WordTextColor | undefined;
  readonly colorSlot: WordThemeColorSlot | null;
  readonly align: string;
  readonly outlineLevel: string;
  readonly spaceBeforePt: string;
  readonly spaceAfterPt: string;
  readonly lineSpacing: string;
  /** Preserve custom/atLeast/exactly lineSpacing unless the user chooses another preset. */
  readonly originalLineSpacing: TextDocLineSpacing | undefined;
}

export interface TextDocStyleInspectorProps {
  readonly session: TextDocSession | null;
  readonly readonly: boolean;
  readonly isPrintMode?: boolean;
}

function readServerFontFamilies(): string[] {
  try {
    return TextUtils.getFontFamilies();
  } catch {
    return [];
  }
}

function toTriState(val: boolean | undefined): TriToggleState {
  if (val === true) return "on";
  if (val === false) return "off";
  return "inherit";
}

function cycleTriState(state: TriToggleState): TriToggleState {
  if (state === "inherit") return "on";
  if (state === "on") return "off";
  return "inherit";
}

function encodeLineSpacing(ls: TextDocLineSpacing | undefined): string {
  if (!ls) return INHERIT_SENTINEL;
  if (ls.rule === "multiple") {
    const rounded = Number(ls.value.toFixed(2));
    if ((LINE_SPACING_PRESET_VALUES as readonly number[]).includes(rounded)) {
      return String(rounded);
    }
  }
  return KEEP_ORIGINAL_SENTINEL;
}

function parseValidatedPt(
  raw: string,
  min: number,
  max: number,
  roundHalf = false,
):
  | { readonly ok: true; readonly value: number | undefined }
  | { readonly ok: false } {
  const trimmed = raw.trim().replace(",", ".");
  if (!trimmed) return { ok: true, value: undefined };
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed < min || parsed > max) {
    return { ok: false };
  }
  const value = roundHalf
    ? Math.round(parsed * 2) / 2
    : Math.round(parsed * 100) / 100;
  return { ok: true, value };
}

function isSameRgb(a: WordRgbTuple, b: WordRgbTuple): boolean {
  return a[0] === b[0] && a[1] === b[1] && a[2] === b[2];
}

function isValidWordTextColor(val: unknown): val is WordTextColor {
  if (val === "Auto") return true;
  if (
    typeof val === "object" &&
    val !== null &&
    "Rgb" in val &&
    Array.isArray((val as { Rgb: unknown }).Rgb) &&
    (val as { Rgb: unknown[] }).Rgb.length === 3
  ) {
    return (val as { Rgb: unknown[] }).Rgb.every(
      (n) => typeof n === "number" && Number.isFinite(n),
    );
  }
  return false;
}

function resolveInitialColorSlot(
  color: WordTextColor | undefined,
): WordThemeColorSlot | null {
  if (typeof color !== "object" || color === null) return null;
  const hit = DEFAULT_WORD_THEME_COLORS.find((entry) =>
    isSameRgb(color.Rgb, entry.rgb),
  );
  return hit?.slot ?? null;
}

function buildDraftFromStyle(style: TextDocStyle): StyleDraft {
  const chr = style.chr ?? {};
  const para = style.para ?? {};
  const kind = style.kind === "character" ? "character" : "paragraph";
  const fontVal = chr.font ?? INHERIT_SENTINEL;
  const validColor = isValidWordTextColor(chr.color) ? chr.color : undefined;
  return {
    mode: "edit",
    styleId: style.id,
    name: style.name,
    kind,
    basedOn: style.basedOn ?? NONE_SENTINEL,
    next: style.next ?? NONE_SENTINEL,
    quick: Boolean(style.quick),
    seedFromSelection: false,
    font: fontVal,
    initialFont: fontVal,
    sizePt: typeof chr.size === "number" ? String(chr.size) : "",
    bold: toTriState(chr.bold),
    italic: toTriState(chr.italic),
    underline:
      chr.underline === undefined
        ? "inherit"
        : chr.underline === "none"
          ? "off"
          : "on",
    originalUnderline: chr.underline,
    underlineTouched: false,
    color: validColor,
    colorSlot: resolveInitialColorSlot(validColor),
    align: para.align ?? INHERIT_SENTINEL,
    outlineLevel:
      typeof para.outlineLevel === "number" &&
      para.outlineLevel >= 0 &&
      para.outlineLevel <= 8
        ? String(para.outlineLevel)
        : para.outlineLevel === 9
          ? "body"
          : INHERIT_SENTINEL,
    spaceBeforePt:
      typeof para.spaceBefore === "number" ? String(para.spaceBefore) : "",
    spaceAfterPt:
      typeof para.spaceAfter === "number" ? String(para.spaceAfter) : "",
    lineSpacing: encodeLineSpacing(para.lineSpacing),
    originalLineSpacing: para.lineSpacing
      ? structuredClone(para.lineSpacing)
      : undefined,
  };
}

function buildCreateDraft(
  sheet: TextDocStyleSheet,
  baseStyleId: string,
  chr: TextDocCharProps | undefined,
  para: TextDocParaProps | undefined,
  seedFromSelection: boolean,
): StyleDraft {
  const hasNormal = sheet.styles.some((s) => s.id === "Normal");
  const fontVal = chr?.font ?? INHERIT_SENTINEL;
  const validColor = isValidWordTextColor(chr?.color) ? chr.color : undefined;
  return {
    mode: "create",
    styleId: null,
    name: "",
    kind: "paragraph",
    basedOn: baseStyleId || NONE_SENTINEL,
    next: hasNormal ? "Normal" : NONE_SENTINEL,
    quick: true,
    seedFromSelection,
    font: fontVal,
    initialFont: INHERIT_SENTINEL,
    sizePt: typeof chr?.size === "number" ? String(chr.size) : "",
    bold: toTriState(chr?.bold),
    italic: toTriState(chr?.italic),
    underline:
      chr?.underline === undefined
        ? "inherit"
        : chr.underline === "none"
          ? "off"
          : "on",
    originalUnderline: chr?.underline,
    underlineTouched: false,
    color: validColor,
    colorSlot: resolveInitialColorSlot(validColor),
    align: para?.align ?? INHERIT_SENTINEL,
    outlineLevel:
      typeof para?.outlineLevel === "number" &&
      para.outlineLevel >= 0 &&
      para.outlineLevel <= 8
        ? String(para.outlineLevel)
        : para?.outlineLevel === 9
          ? "body"
          : INHERIT_SENTINEL,
    spaceBeforePt:
      typeof para?.spaceBefore === "number" ? String(para.spaceBefore) : "",
    spaceAfterPt:
      typeof para?.spaceAfter === "number" ? String(para.spaceAfter) : "",
    lineSpacing: encodeLineSpacing(para?.lineSpacing),
    originalLineSpacing: para?.lineSpacing
      ? structuredClone(para.lineSpacing)
      : undefined,
  };
}

/**
 * Right-Sidebar Styles Inspector (`surfaceId="styles"`, `WD-07b`).
 *
 * Inspects active paragraph/character formatting, applies styles to the active
 * selection, creates custom styles (optionally seeded from selection), edits
 * existing styles with cycle-safe `basedOn` validation and tri-state
 * inheritance, updates styles from selection, and deletes non-builtin custom
 * styles.
 */
export function TextDocStyleInspector({
  session,
  readonly,
  isPrintMode = false,
}: TextDocStyleInspectorProps) {
  const t = useI18n();
  const { openConfirmModal } = useConfirmModal();
  const [tick, setTick] = useState(0);
  const [searchQuery, setSearchQuery] = useState("");
  const [kindFilter, setKindFilter] = useState<StyleFilterKind>("all");
  const [draft, setDraft] = useState<StyleDraft | null>(null);
  const [draftError, setDraftError] = useState<string | null>(null);

  useEffect(() => {
    if (!session) return;
    const unsubSession = session.subscribe(() => setTick((v) => v + 1));
    const unsubMarks = subscribePendingTypingMarks(session, () =>
      setTick((v) => v + 1),
    );
    return () => {
      unsubSession();
      unsubMarks();
    };
  }, [session]);

  const disabled = readonly || isPrintMode || !session || session.readonly;

  // Close the modal cleanly if the document transitions to read-only or Print Preview.
  useEffect(() => {
    if (disabled && draft !== null) {
      setDraft(null);
      setDraftError(null);
    }
  }, [disabled, draft]);

  const activeStoryId = session?.selection?.storyId ?? BODY_STORY_ID;

  const numberFormat = useMemo(
    () =>
      new Intl.NumberFormat(t.language, {
        minimumFractionDigits: 0,
        maximumFractionDigits: 2,
      }),
    [t.language],
  );

  const spacingFormat = useMemo(
    () =>
      new Intl.NumberFormat(t.language, {
        minimumFractionDigits: 1,
        maximumFractionDigits: 2,
      }),
    [t.language],
  );

  const {
    sheet,
    activeChar,
    activePara,
    activeParaStyleId,
    activeCharStyleId,
  } = useMemo(() => {
    void tick;
    if (!session) {
      return {
        sheet: null,
        activeChar: null,
        activePara: null,
        activeParaStyleId: "Normal",
        activeCharStyleId: null as string | null,
      };
    }
    const currentSheet = getTextDocStyleSheet(session.ydoc);
    const active = inspectActiveWordFormatting(session, activeStoryId);
    const resolved = resolveWordSelection(session, activeStoryId);
    const firstPara = resolved.paragraphs[0];
    return {
      sheet: currentSheet,
      activeChar: active.char,
      activePara: active.para,
      activeParaStyleId:
        firstPara?.props?.style ?? active.para?.style ?? "Normal",
      activeCharStyleId: readActiveCharStyleId(session, activeStoryId),
    };
  }, [activeStoryId, session, tick]);

  const filteredStyles = useMemo(() => {
    if (!sheet) return [];
    const q = searchQuery.trim().toLowerCase();
    return sheet.styles
      .filter((style) => {
        if (style.hidden) return false;
        if (style.kind !== "paragraph" && style.kind !== "character") {
          return false;
        }
        if (kindFilter !== "all" && style.kind !== kindFilter) return false;
        if (q && !style.name.toLowerCase().includes(q)) return false;
        return true;
      })
      .sort((a, b) => {
        if (Boolean(a.quick) !== Boolean(b.quick)) return a.quick ? -1 : 1;
        const pa = a.priority ?? 99;
        const pb = b.priority ?? 99;
        if (pa !== pb) return pa - pb;
        return a.name.localeCompare(b.name);
      });
  }, [kindFilter, searchQuery, sheet]);

  const activeStyleEntry = useMemo(
    () => sheet?.styles.find((s) => s.id === activeParaStyleId) ?? null,
    [activeParaStyleId, sheet],
  );

  const activeCharStyleName = useMemo(() => {
    if (!activeCharStyleId) return null;
    return (
      sheet?.styles.find((s) => s.id === activeCharStyleId)?.name ??
      activeCharStyleId
    );
  }, [activeCharStyleId, sheet]);

  const serverFonts = useMemo(() => readServerFontFamilies(), []);

  const alignLabelMap = useMemo<Record<TextDocAlign, string>>(
    () => ({
      left: t["com.myoxus.editor.toolbar.align-left"](),
      center: t["com.myoxus.editor.toolbar.align-center"](),
      right: t["com.myoxus.editor.toolbar.align-right"](),
      justify: t["com.myoxus.text-doc.ribbon.align-justify"](),
      distribute: t["com.myoxus.text-doc.styles.align-distribute"](),
    }),
    [t],
  );

  const themeSlotLabels = useMemo<Record<WordThemeColorSlot, string>>(
    () => ({
      dk1: t["com.myoxus.text-doc.color.dk1"](),
      lt1: t["com.myoxus.text-doc.color.lt1"](),
      dk2: t["com.myoxus.text-doc.color.dk2"](),
      lt2: t["com.myoxus.text-doc.color.lt2"](),
      accent1: t["com.myoxus.text-doc.color.accent1"](),
      accent2: t["com.myoxus.text-doc.color.accent2"](),
      accent3: t["com.myoxus.text-doc.color.accent3"](),
      accent4: t["com.myoxus.text-doc.color.accent4"](),
      accent5: t["com.myoxus.text-doc.color.accent5"](),
      accent6: t["com.myoxus.text-doc.color.accent6"](),
      hlink: t["com.myoxus.text-doc.color.hlink"](),
      folHlink: t["com.myoxus.text-doc.color.fol-hlink"](),
    }),
    [t],
  );

  const triStateLabel = useCallback(
    (state: TriToggleState): string => {
      if (state === "on") return t["com.myoxus.text-doc.styles.state-on"]();
      if (state === "off") return t["com.myoxus.text-doc.styles.state-off"]();
      return t["com.myoxus.text-doc.styles.state-inherit"]();
    },
    [t],
  );

  const captureCurrentFormatting = useCallback(
    (resolveInherited: boolean) => {
      if (!session) return null;
      const sel =
        session.selection ??
        (() => {
          const first = resolveWordSelection(session, activeStoryId)
            .paragraphs[0];
          if (!first) return null;
          return {
            kind: "text" as const,
            storyId: activeStoryId,
            anchor: { blockId: first.blockId, offset: 0 },
            focus: { blockId: first.blockId, offset: 0 },
          };
        })();
      if (!sel) return null;
      return captureFormatPainterSnapshot(session.ydoc, sel, {
        includePara: true,
        resolveInherited,
      });
    },
    [activeStoryId, session],
  );

  const handleOpenCreate = useCallback(() => {
    if (disabled || !sheet) return;
    const snap = captureCurrentFormatting(false);
    const baseId =
      activeStyleEntry?.kind === "paragraph"
        ? activeStyleEntry.id
        : sheet.styles.some((s) => s.id === "Normal")
          ? "Normal"
          : "";
    setDraft(
      buildCreateDraft(sheet, baseId, snap?.charProps, snap?.paraProps, true),
    );
    setDraftError(null);
  }, [activeStyleEntry, captureCurrentFormatting, disabled, sheet]);

  const handleOpenEdit = useCallback(
    (style: TextDocStyle) => {
      if (disabled) return;
      setDraft(buildDraftFromStyle(style));
      setDraftError(null);
    },
    [disabled],
  );

  const handleToggleQuick = useCallback(
    (style: TextDocStyle) => {
      if (disabled || !session) return;
      updateStyle(
        session.ydoc,
        style.id,
        { quick: !style.quick },
        session.localOrigin,
      );
    },
    [disabled, session],
  );

  const handleUpdateFromSelection = useCallback(
    (style: TextDocStyle) => {
      if (disabled || !session) return;
      // When sampling from a paragraph styled with a *different* style,
      // resolve inherited properties so updating e.g. Heading 1 from a Quote
      // paragraph captures Quote's visible formatting rather than an empty diff.
      const activeTargetId =
        style.kind === "character" ? activeCharStyleId : activeParaStyleId;
      const isSameStyle = activeTargetId === style.id;
      const snap = captureCurrentFormatting(!isSameStyle);
      if (!snap) return;

      const patchChr = structuredClone(snap.charProps);
      delete patchChr.style;
      const nextChr = isSameStyle
        ? overlayCharProps(style.chr ?? {}, patchChr)
        : patchChr;

      if (style.kind === "paragraph") {
        const patchPara = structuredClone(snap.paraProps ?? {});
        delete patchPara.style;
        const nextPara = isSameStyle
          ? overlayParaProps(style.para ?? {}, patchPara)
          : patchPara;
        updateStyle(
          session.ydoc,
          style.id,
          { chr: nextChr, para: nextPara },
          session.localOrigin,
        );
      } else {
        updateStyle(
          session.ydoc,
          style.id,
          { chr: nextChr },
          session.localOrigin,
        );
      }
    },
    [
      activeCharStyleId,
      activeParaStyleId,
      captureCurrentFormatting,
      disabled,
      session,
    ],
  );

  const handleDeleteStyle = useCallback(
    (style: TextDocStyle) => {
      if (disabled || !session || style.builtin) return;
      openConfirmModal({
        title: t["com.myoxus.text-doc.styles.delete-confirm-title"](),
        description: t["com.myoxus.text-doc.styles.delete-confirm-description"](
          { name: style.name },
        ),
        confirmText: t["Delete"](),
        confirmButtonOptions: { variant: "error" },
        onConfirm: () => {
          deleteCustomStyle(session.ydoc, style.id, session.localOrigin);
        },
      });
    },
    [disabled, openConfirmModal, session, t],
  );

  const handleToggleSeedFromSelection = useCallback(
    (checked: boolean) => {
      if (!sheet) return;
      setDraft((prev) => {
        if (!prev || prev.mode !== "create") return prev;
        if (!checked) {
          return {
            ...prev,
            seedFromSelection: false,
            font: INHERIT_SENTINEL,
            sizePt: "",
            bold: "inherit",
            italic: "inherit",
            underline: "inherit",
            originalUnderline: undefined,
            underlineTouched: false,
            color: undefined,
            colorSlot: null,
            align: INHERIT_SENTINEL,
            outlineLevel: INHERIT_SENTINEL,
            spaceBeforePt: "",
            spaceAfterPt: "",
            lineSpacing: INHERIT_SENTINEL,
            originalLineSpacing: undefined,
          };
        }
        const snap = captureCurrentFormatting(false);
        const seeded = buildCreateDraft(
          sheet,
          prev.basedOn === NONE_SENTINEL ? "" : prev.basedOn,
          snap?.charProps,
          snap?.paraProps,
          true,
        );
        return {
          ...seeded,
          name: prev.name,
          kind: prev.kind,
          basedOn: prev.basedOn,
          next: prev.next,
          quick: prev.quick,
        };
      });
    },
    [captureCurrentFormatting, sheet],
  );

  const handleSaveDraft = useCallback(() => {
    if (!draft || !session || !sheet || disabled) return;
    const trimmedName = draft.name.trim();
    if (!trimmedName) {
      setDraftError(t["com.myoxus.text-doc.styles.name-required"]());
      return;
    }

    const duplicate = sheet.styles.some(
      (s) =>
        s.id !== draft.styleId &&
        s.name.trim().toLowerCase() === trimmedName.toLowerCase(),
    );
    if (duplicate) {
      setDraftError(t["com.myoxus.text-doc.styles.duplicate-name"]());
      return;
    }

    const basedOn =
      draft.basedOn === NONE_SENTINEL ? null : draft.basedOn.trim() || null;
    const next =
      draft.kind === "paragraph" && draft.next !== NONE_SENTINEL
        ? draft.next.trim() || null
        : null;

    if (
      draft.mode === "edit" &&
      draft.styleId &&
      basedOn &&
      wouldCreateStyleCycle(sheet, draft.styleId, basedOn)
    ) {
      setDraftError(t["com.myoxus.text-doc.styles.cycle-error"]());
      return;
    }

    const parsedSize = parseValidatedPt(draft.sizePt, 1, 400, true);
    if (!parsedSize.ok) {
      setDraftError(t["com.myoxus.text-doc.styles.invalid-number"]());
      return;
    }

    const parsedBefore =
      draft.kind === "paragraph"
        ? parseValidatedPt(draft.spaceBeforePt, 0, 1584)
        : ({ ok: true, value: undefined } as const);
    const parsedAfter =
      draft.kind === "paragraph"
        ? parseValidatedPt(draft.spaceAfterPt, 0, 1584)
        : ({ ok: true, value: undefined } as const);
    if (!parsedBefore.ok || !parsedAfter.ok) {
      setDraftError(t["com.myoxus.text-doc.styles.invalid-number"]());
      return;
    }

    const existingStyle =
      draft.mode === "edit" && draft.styleId
        ? sheet.styles.find((s) => s.id === draft.styleId)
        : undefined;

    const chr: TextDocCharProps = existingStyle?.chr
      ? structuredClone(existingStyle.chr)
      : {};
    if (draft.font !== draft.initialFont || draft.mode === "create") {
      delete chr.fontAsciiTheme;
      delete chr.fontHansiTheme;
      if (draft.font === INHERIT_SENTINEL) {
        delete chr.font;
      } else {
        const sanitized = sanitizeWordFontName(draft.font);
        if (sanitized) chr.font = sanitized;
      }
    }
    if (parsedSize.value !== undefined) {
      chr.size = parsedSize.value;
    } else {
      delete chr.size;
    }
    if (draft.bold === "inherit") {
      delete chr.bold;
    } else {
      chr.bold = draft.bold === "on";
    }
    if (draft.italic === "inherit") {
      delete chr.italic;
    } else {
      chr.italic = draft.italic === "on";
    }
    if (draft.underline === "inherit") {
      delete chr.underline;
    } else if (draft.underline === "off") {
      chr.underline = "none";
    } else if (
      !draft.underlineTouched &&
      draft.originalUnderline &&
      draft.originalUnderline !== "none"
    ) {
      chr.underline = draft.originalUnderline;
    } else {
      chr.underline = "single";
    }
    if (draft.color !== undefined) {
      chr.color = draft.color;
    } else {
      delete chr.color;
    }

    const para: TextDocParaProps =
      draft.kind === "paragraph" && existingStyle?.para
        ? structuredClone(existingStyle.para)
        : {};
    if (draft.kind === "paragraph") {
      if (draft.align === INHERIT_SENTINEL) {
        delete para.align;
      } else {
        para.align = draft.align as TextDocAlign;
      }
      if (draft.outlineLevel === INHERIT_SENTINEL) {
        delete para.outlineLevel;
      } else if (draft.outlineLevel === "body") {
        para.outlineLevel = 9;
      } else {
        para.outlineLevel = Number(draft.outlineLevel);
      }
      if (parsedBefore.value !== undefined) {
        para.spaceBefore = parsedBefore.value;
      } else {
        delete para.spaceBefore;
      }
      if (parsedAfter.value !== undefined) {
        para.spaceAfter = parsedAfter.value;
      } else {
        delete para.spaceAfter;
      }
      if (draft.lineSpacing === KEEP_ORIGINAL_SENTINEL) {
        if (draft.originalLineSpacing) {
          para.lineSpacing = structuredClone(draft.originalLineSpacing);
        }
      } else if (draft.lineSpacing === INHERIT_SENTINEL) {
        delete para.lineSpacing;
      } else {
        const mult = Number(draft.lineSpacing);
        if (Number.isFinite(mult) && mult > 0) {
          para.lineSpacing = { rule: "multiple", value: mult };
        }
      }
    }

    try {
      if (draft.mode === "create") {
        session.ydoc.transact(() => {
          const created = createCustomStyle(
            session.ydoc,
            {
              name: trimmedName,
              kind: draft.kind,
              basedOn,
              next,
              quick: draft.quick,
              chr,
              para: draft.kind === "paragraph" ? para : undefined,
            },
            session.localOrigin,
          );
          applyWordStyleToSelection(session, activeStoryId, created);
        }, session.localOrigin);
      } else if (draft.styleId) {
        updateStyle(
          session.ydoc,
          draft.styleId,
          {
            name: trimmedName,
            basedOn,
            next,
            quick: draft.quick,
            chr,
            ...(draft.kind === "paragraph" ? { para } : {}),
          },
          session.localOrigin,
        );
      }
      setDraft(null);
      setDraftError(null);
    } catch {
      setDraftError(t["com.myoxus.text-doc.styles.save-failed"]());
    }
  }, [activeStoryId, disabled, draft, session, sheet, t]);

  const basedOnOptions = useMemo(() => {
    const noneOption = {
      value: NONE_SENTINEL,
      label: t["com.myoxus.text-doc.styles.based-on-none"](),
    };
    if (!sheet || !draft) return [noneOption];
    return [
      noneOption,
      ...sheet.styles
        .filter((candidate) => {
          if (candidate.hidden || candidate.kind !== draft.kind) return false;
          if (
            draft.mode === "edit" &&
            draft.styleId &&
            wouldCreateStyleCycle(sheet, draft.styleId, candidate.id)
          ) {
            return false;
          }
          return true;
        })
        .map((candidate) => ({ value: candidate.id, label: candidate.name })),
    ];
  }, [draft, sheet, t]);

  const nextStyleOptions = useMemo(() => {
    const noneOption = {
      value: NONE_SENTINEL,
      label: t["com.myoxus.text-doc.styles.none"](),
    };
    if (!sheet) return [noneOption];
    return [
      noneOption,
      ...sheet.styles
        .filter((s) => !s.hidden && s.kind === "paragraph")
        .map((s) => ({ value: s.id, label: s.name })),
    ];
  }, [sheet, t]);

  const fontOptions = useMemo(() => {
    const opts = [
      {
        value: INHERIT_SENTINEL,
        label: t["com.myoxus.text-doc.styles.inherit"](),
      },
      ...serverFonts.map((font) => ({ value: font, label: font })),
    ];
    if (
      draft?.font &&
      draft.font !== INHERIT_SENTINEL &&
      !opts.some((o) => o.value === draft.font)
    ) {
      opts.push({ value: draft.font, label: draft.font });
    }
    return opts;
  }, [draft?.font, serverFonts, t]);

  const alignOptions = useMemo(
    () => [
      {
        value: INHERIT_SENTINEL,
        label: t["com.myoxus.text-doc.styles.inherit"](),
      },
      { value: "left", label: alignLabelMap.left },
      { value: "center", label: alignLabelMap.center },
      { value: "right", label: alignLabelMap.right },
      { value: "justify", label: alignLabelMap.justify },
      { value: "distribute", label: alignLabelMap.distribute },
    ],
    [alignLabelMap, t],
  );

  const outlineOptions = useMemo(
    () => [
      {
        value: INHERIT_SENTINEL,
        label: t["com.myoxus.text-doc.styles.inherit"](),
      },
      {
        value: "body",
        label: t["com.myoxus.text-doc.styles.outline-body"](),
      },
      ...Array.from({ length: 9 }, (_, i) => ({
        value: String(i),
        label: t["com.myoxus.text-doc.styles.outline-level-n"]({
          level: String(i + 1),
        }),
      })),
    ],
    [t],
  );

  const lineSpacingOptions = useMemo(() => {
    const opts = [
      {
        value: INHERIT_SENTINEL,
        label: t["com.myoxus.text-doc.styles.inherit"](),
      },
      ...LINE_SPACING_PRESET_VALUES.map((val) => ({
        value: String(val),
        label: spacingFormat.format(val),
      })),
    ];
    if (
      draft?.originalLineSpacing &&
      encodeLineSpacing(draft.originalLineSpacing) === KEEP_ORIGINAL_SENTINEL
    ) {
      opts.push({
        value: KEEP_ORIGINAL_SENTINEL,
        label: t["com.myoxus.text-doc.styles.custom-value"](),
      });
    }
    return opts;
  }, [draft?.originalLineSpacing, spacingFormat, t]);

  if (!session || !sheet) {
    return (
      <Stack gap="sm" p="xs" data-testid="text-doc-styles-inspector">
        <SettingsNotice tone="neutral">
          {t["com.myoxus.text-doc.styles.readonly-hint"]()}
        </SettingsNotice>
      </Stack>
    );
  }

  const activeSummaryParts: string[] = [];
  if (activeChar?.font) activeSummaryParts.push(activeChar.font);
  if (typeof activeChar?.size === "number") {
    activeSummaryParts.push(`${numberFormat.format(activeChar.size)} pt`);
  }
  if (activeChar?.bold) activeSummaryParts.push(t["Bold"]());
  if (activeChar?.italic) {
    activeSummaryParts.push(t["com.myoxus.keyboardShortcuts.italic"]());
  }
  if (activePara?.align) {
    activeSummaryParts.push(
      alignLabelMap[activePara.align] ?? activePara.align,
    );
  }

  return (
    <Stack gap="sm" p="xs" data-testid="text-doc-styles-inspector">
      {disabled ? (
        <SettingsNotice tone="neutral">
          {isPrintMode
            ? t["com.myoxus.text-doc.styles.readonly-hint"]()
            : t["com.myoxus.text-doc.styles.readonly-doc-hint"]()}
        </SettingsNotice>
      ) : null}

      {/* Active Selection Formatting Summary */}
      <Card padding="sm">
        <Stack gap="2xs">
          <Group justify="space-between" align="center" gap="xs" wrap="nowrap">
            <MyoxusText typographySlot="label-compact" tone="secondary">
              {t["com.myoxus.text-doc.styles.active-selection"]()}
            </MyoxusText>
            <IconButton
              size="xs"
              variant="plain"
              disabled={disabled}
              aria-label={t[
                "com.myoxus.presentation.toolbar.clear-formatting"
              ]()}
              tooltip={t["com.myoxus.presentation.toolbar.clear-formatting"]()}
              data-testid="text-doc-styles-clear-formatting"
              onClick={() => clearWordFormatting(session, activeStoryId)}
            >
              <EraserIcon />
            </IconButton>
          </Group>
          <Group gap="xs" wrap="wrap" align="center">
            <Badge tone="info" data-testid="text-doc-styles-active-para-badge">
              {activeStyleEntry?.name ?? activeParaStyleId}
            </Badge>
            {activeCharStyleName ? (
              <Badge tone="neutral">{activeCharStyleName}</Badge>
            ) : null}
          </Group>
          {activeSummaryParts.length > 0 ? (
            <MyoxusText typographySlot="caption" tone="secondary">
              {activeSummaryParts.join(" · ")}
            </MyoxusText>
          ) : null}
          {activeStyleEntry && !disabled ? (
            <Button
              size="compact"
              variant="plain"
              justifyContent="flex-start"
              prefix={<ResetIcon />}
              data-testid="text-doc-styles-update-active"
              onClick={() => handleUpdateFromSelection(activeStyleEntry)}
            >
              {t["com.myoxus.text-doc.styles.update-from-selection"]()}
            </Button>
          ) : null}
        </Stack>
      </Card>

      {/* Search, Kind Filter & Create Trigger */}
      <Stack gap="xs">
        <Group justify="space-between" align="center" gap="xs" wrap="wrap">
          <Group gap="2xs" wrap="wrap">
            {(
              [
                ["all", t["com.myoxus.text-doc.styles.filter-all"]()],
                ["paragraph", t["com.myoxus.text-doc.styles.kind-paragraph"]()],
                ["character", t["com.myoxus.text-doc.styles.kind-character"]()],
              ] as const
            ).map(([value, label]) => (
              <Button
                key={value}
                size="compact"
                variant={kindFilter === value ? "primary" : "plain"}
                aria-pressed={kindFilter === value}
                data-testid={`text-doc-styles-filter-${value}`}
                onClick={() => setKindFilter(value)}
              >
                {label}
              </Button>
            ))}
          </Group>
          <Button
            size="compact"
            variant="secondary"
            prefix={<PlusIcon />}
            disabled={disabled}
            data-testid="text-doc-style-create-btn"
            onClick={handleOpenCreate}
          >
            {t["com.myoxus.text-doc.styles.new"]()}
          </Button>
        </Group>

        <Input
          placeholder={t["Quick search"]()}
          value={searchQuery}
          block
          data-testid="text-doc-styles-search"
          onChange={setSearchQuery}
        />
      </Stack>

      <Divider />

      {/* Live Style List */}
      <Stack gap="2xs" data-testid="text-doc-styles-list">
        {filteredStyles.length === 0 ? (
          <MyoxusText typographySlot="body-small" tone="secondary">
            {t["com.myoxus.text-doc.styles.empty-search"]()}
          </MyoxusText>
        ) : (
          filteredStyles.map((style) => {
            const isActive =
              style.kind === "character"
                ? activeCharStyleId === style.id
                : activeParaStyleId === style.id;
            const { textStyle, swatchCss } = describeStylePreview(sheet, style);

            return (
              <Group
                key={style.id}
                justify="space-between"
                align="center"
                gap="2xs"
                wrap="nowrap"
                data-testid={`text-doc-style-row-${style.id}`}
                data-active={isActive ? "true" : "false"}
              >
                <Button
                  size="compact"
                  variant={isActive ? "secondary" : "plain"}
                  justifyContent="flex-start"
                  disabled={disabled}
                  style={{ flex: 1, minWidth: 0 }}
                  data-testid={`text-doc-style-apply-${style.id}`}
                  onClick={() =>
                    applyWordStyleToSelection(session, activeStoryId, style)
                  }
                >
                  <Group gap="xs" wrap="nowrap" align="center" miw={0}>
                    {swatchCss ? (
                      <span
                        aria-hidden="true"
                        style={{
                          backgroundColor: swatchCss,
                          border: "thin solid var(--myoxus-border-color)",
                          borderRadius: "50%",
                          display: "inline-block",
                          flexShrink: 0,
                          height: "0.5rem",
                          width: "0.5rem",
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
                    <MyoxusText
                      typographySlot="caption"
                      tone="secondary"
                      component="span"
                    >
                      {style.kind === "character" ? "a" : "¶"}
                    </MyoxusText>
                    {style.quick ? (
                      <Badge tone="neutral">
                        {t["com.myoxus.text-doc.styles.quick-badge"]()}
                      </Badge>
                    ) : null}
                  </Group>
                </Button>

                {!disabled ? (
                  <Menu
                    items={
                      <>
                        <MenuItem
                          prefixIcon={<EditIcon />}
                          data-testid={`text-doc-style-edit-${style.id}`}
                          onSelect={() => handleOpenEdit(style)}
                        >
                          {t["Edit"]()}
                        </MenuItem>
                        <MenuItem
                          prefixIcon={<ResetIcon />}
                          data-testid={`text-doc-style-update-sel-${style.id}`}
                          onSelect={() => handleUpdateFromSelection(style)}
                        >
                          {t[
                            "com.myoxus.text-doc.styles.update-from-selection"
                          ]()}
                        </MenuItem>
                        <MenuItem
                          checked={Boolean(style.quick)}
                          onSelect={() => handleToggleQuick(style)}
                        >
                          {t["com.myoxus.text-doc.styles.show-in-gallery"]()}
                        </MenuItem>
                        {!style.builtin ? (
                          <>
                            <MenuSeparator />
                            <MenuItem
                              type="danger"
                              prefixIcon={<DeleteIcon />}
                              data-testid={`text-doc-style-delete-${style.id}`}
                              onSelect={() => handleDeleteStyle(style)}
                            >
                              {t["Delete"]()}
                            </MenuItem>
                          </>
                        ) : null}
                      </>
                    }
                  >
                    <IconButton
                      size="xs"
                      variant="plain"
                      aria-label={`${t["com.myoxus.text-doc.styles.actions"]()} · ${style.name}`}
                      data-testid={`text-doc-style-menu-${style.id}`}
                    >
                      <MoreHorizontalIcon />
                    </IconButton>
                  </Menu>
                ) : null}
              </Group>
            );
          })
        )}
      </Stack>

      {/* Create / Edit Style Modal */}
      <Modal
        open={draft !== null}
        scrollable
        onOpenChange={(open) => {
          if (!open) {
            setDraft(null);
            setDraftError(null);
          }
        }}
        title={
          draft?.mode === "edit"
            ? t["com.myoxus.text-doc.styles.edit-title"]()
            : t["com.myoxus.text-doc.styles.create-title"]()
        }
        contentOptions={{ "data-testid": "text-doc-style-modal" }}
      >
        {draft ? (
          <Stack gap="sm">
            <Input
              label={t["com.myoxus.text-doc.styles.name"]()}
              value={draft.name}
              block
              disabled={disabled}
              data-testid="text-doc-style-name-input"
              onChange={(value) => {
                setDraft((prev) => (prev ? { ...prev, name: value } : prev));
                if (draftError) setDraftError(null);
              }}
              onEnter={handleSaveDraft}
            />

            <Group gap="sm" grow>
              {draft.mode === "create" ? (
                <Select
                  label={t["com.myoxus.text-doc.styles.kind"]()}
                  value={draft.kind}
                  block
                  disabled={disabled}
                  data={[
                    {
                      value: "paragraph",
                      label: t["com.myoxus.text-doc.styles.kind-paragraph"](),
                    },
                    {
                      value: "character",
                      label: t["com.myoxus.text-doc.styles.kind-character"](),
                    },
                  ]}
                  data-testid="text-doc-style-kind-select"
                  onChange={(val) => {
                    if (val === "paragraph" || val === "character") {
                      setDraft((prev) =>
                        prev
                          ? {
                              ...prev,
                              kind: val as Extract<
                                TextDocStyleKind,
                                "paragraph" | "character"
                              >,
                              basedOn: NONE_SENTINEL,
                            }
                          : prev,
                      );
                    }
                  }}
                />
              ) : (
                <Stack gap="2xs">
                  <MyoxusText typographySlot="label-compact" tone="secondary">
                    {t["com.myoxus.text-doc.styles.kind"]()}
                  </MyoxusText>
                  <Badge tone="info">
                    {draft.kind === "character"
                      ? t["com.myoxus.text-doc.styles.kind-character"]()
                      : t["com.myoxus.text-doc.styles.kind-paragraph"]()}
                  </Badge>
                </Stack>
              )}

              <Select
                label={t["com.myoxus.text-doc.styles.based-on"]()}
                value={draft.basedOn}
                block
                disabled={disabled}
                data={basedOnOptions}
                data-testid="text-doc-style-basedon-select"
                onChange={(val) => {
                  if (val !== null) {
                    setDraft((prev) =>
                      prev ? { ...prev, basedOn: val } : prev,
                    );
                  }
                }}
              />
            </Group>

            {draft.kind === "paragraph" ? (
              <Select
                label={t["com.myoxus.text-doc.styles.next-style"]()}
                value={draft.next}
                block
                disabled={disabled}
                data={nextStyleOptions}
                data-testid="text-doc-style-next-select"
                onChange={(val) => {
                  if (val !== null) {
                    setDraft((prev) => (prev ? { ...prev, next: val } : prev));
                  }
                }}
              />
            ) : null}

            <Group gap="md" wrap="wrap">
              <Checkbox
                checked={draft.quick}
                disabled={disabled}
                label={t["com.myoxus.text-doc.styles.show-in-gallery"]()}
                data-testid="text-doc-style-quick-checkbox"
                onChange={(_ev, checked) =>
                  setDraft((prev) =>
                    prev ? { ...prev, quick: checked } : prev,
                  )
                }
              />
              {draft.mode === "create" ? (
                <Checkbox
                  checked={draft.seedFromSelection}
                  disabled={disabled}
                  label={t["com.myoxus.text-doc.styles.seed-from-selection"]()}
                  data-testid="text-doc-style-seed-checkbox"
                  onChange={(_ev, checked) =>
                    handleToggleSeedFromSelection(checked)
                  }
                />
              ) : null}
            </Group>

            <Divider />

            {/* Character formatting controls */}
            <Group gap="sm" grow align="flex-end">
              <Select
                label={t["com.myoxus.editor.toolbar.font"]()}
                value={draft.font}
                block
                disabled={disabled}
                data={fontOptions}
                data-testid="text-doc-style-font-select"
                onChange={(val) => {
                  if (val !== null) {
                    setDraft((prev) => (prev ? { ...prev, font: val } : prev));
                  }
                }}
              />
              <Input
                label={t["com.myoxus.editor.toolbar.font-size"]()}
                placeholder="11"
                value={draft.sizePt}
                block
                disabled={disabled}
                data-testid="text-doc-style-size-input"
                onChange={(value) => {
                  setDraft((prev) =>
                    prev ? { ...prev, sizePt: value } : prev,
                  );
                  if (draftError) setDraftError(null);
                }}
              />
            </Group>

            {/* Tri-state Bold / Italic / Underline controls (Inherited -> On -> Off) */}
            <Group gap="xs" wrap="wrap">
              <Button
                size="compact"
                variant={
                  draft.bold === "on"
                    ? "primary"
                    : draft.bold === "off"
                      ? "secondary"
                      : "plain"
                }
                prefix={<BoldIcon />}
                disabled={disabled}
                aria-pressed={
                  draft.bold === "on"
                    ? true
                    : draft.bold === "off"
                      ? "mixed"
                      : false
                }
                data-testid="text-doc-style-bold-toggle"
                data-state={draft.bold}
                onClick={() =>
                  setDraft((prev) =>
                    prev ? { ...prev, bold: cycleTriState(prev.bold) } : prev,
                  )
                }
              >
                {`${t["Bold"]()}: ${triStateLabel(draft.bold)}`}
              </Button>
              <Button
                size="compact"
                variant={
                  draft.italic === "on"
                    ? "primary"
                    : draft.italic === "off"
                      ? "secondary"
                      : "plain"
                }
                prefix={<ItalicIcon />}
                disabled={disabled}
                aria-pressed={
                  draft.italic === "on"
                    ? true
                    : draft.italic === "off"
                      ? "mixed"
                      : false
                }
                data-testid="text-doc-style-italic-toggle"
                data-state={draft.italic}
                onClick={() =>
                  setDraft((prev) =>
                    prev
                      ? { ...prev, italic: cycleTriState(prev.italic) }
                      : prev,
                  )
                }
              >
                {`${t["com.myoxus.keyboardShortcuts.italic"]()}: ${triStateLabel(draft.italic)}`}
              </Button>
              <Button
                size="compact"
                variant={
                  draft.underline === "on"
                    ? "primary"
                    : draft.underline === "off"
                      ? "secondary"
                      : "plain"
                }
                prefix={<UnderLineIcon />}
                disabled={disabled}
                aria-pressed={
                  draft.underline === "on"
                    ? true
                    : draft.underline === "off"
                      ? "mixed"
                      : false
                }
                data-testid="text-doc-style-underline-toggle"
                data-state={draft.underline}
                onClick={() =>
                  setDraft((prev) =>
                    prev
                      ? {
                          ...prev,
                          underline: cycleTriState(prev.underline),
                          underlineTouched: true,
                        }
                      : prev,
                  )
                }
              >
                {`${t["com.myoxus.keyboardShortcuts.underline"]()}: ${triStateLabel(draft.underline)}`}
              </Button>
            </Group>

            {/* Theme Text Color Swatches (token-backed RGB overrides, zero raw literals) */}
            <Stack gap="2xs">
              <Group
                justify="space-between"
                align="center"
                wrap="wrap"
                gap="xs"
              >
                <MyoxusText typographySlot="label-compact" tone="secondary">
                  {t["com.myoxus.editor.toolbar.text-color"]()}
                </MyoxusText>
                <Group gap="2xs" wrap="nowrap">
                  <Button
                    size="compact"
                    variant={draft.color === undefined ? "secondary" : "plain"}
                    disabled={disabled}
                    aria-pressed={draft.color === undefined}
                    data-testid="text-doc-style-color-inherit"
                    onClick={() =>
                      setDraft((prev) =>
                        prev
                          ? { ...prev, color: undefined, colorSlot: null }
                          : prev,
                      )
                    }
                  >
                    {t["com.myoxus.text-doc.styles.inherit"]()}
                  </Button>
                  <Button
                    size="compact"
                    variant={draft.color === "Auto" ? "secondary" : "plain"}
                    disabled={disabled}
                    aria-pressed={draft.color === "Auto"}
                    data-testid="text-doc-style-color-auto"
                    onClick={() =>
                      setDraft((prev) =>
                        prev
                          ? { ...prev, color: "Auto", colorSlot: null }
                          : prev,
                      )
                    }
                  >
                    {t["com.myoxus.text-doc.ribbon.color-auto"]()}
                  </Button>
                </Group>
              </Group>
              <div className="text-doc-color-row">
                {DEFAULT_WORD_THEME_COLORS.map((entry) => {
                  const hex = rgbToHex(entry.rgb);
                  const isSelected = draft.colorSlot === entry.slot;
                  const swatchStyle: CssVarsStyle = {
                    "--word-swatch-bg": hex,
                    ...(isSelected
                      ? {
                          outline:
                            "0.125rem solid var(--mantine-primary-color-filled)",
                          outlineOffset: "0.0625rem",
                        }
                      : {}),
                  };
                  const label = themeSlotLabels[entry.slot];
                  return (
                    <button
                      key={entry.slot}
                      type="button"
                      disabled={disabled}
                      className="text-doc-color-swatch"
                      style={swatchStyle}
                      title={label}
                      aria-label={label}
                      aria-pressed={isSelected}
                      data-testid={`text-doc-style-color-${entry.slot}`}
                      onClick={() =>
                        setDraft((prev) =>
                          prev
                            ? {
                                ...prev,
                                colorSlot: entry.slot,
                                color: {
                                  Rgb: [
                                    entry.rgb[0],
                                    entry.rgb[1],
                                    entry.rgb[2],
                                  ],
                                },
                              }
                            : prev,
                        )
                      }
                    />
                  );
                })}
              </div>
            </Stack>

            {/* Paragraph formatting controls */}
            {draft.kind === "paragraph" ? (
              <>
                <Divider />
                <Group gap="sm" grow>
                  <Select
                    label={t["com.myoxus.editor.toolbar.alignment"]()}
                    value={draft.align}
                    block
                    disabled={disabled}
                    data={alignOptions}
                    data-testid="text-doc-style-align-select"
                    onChange={(val) => {
                      if (val !== null) {
                        setDraft((prev) =>
                          prev ? { ...prev, align: val } : prev,
                        );
                      }
                    }}
                  />
                  <Select
                    label={t["com.myoxus.text-doc.styles.outline-level"]()}
                    value={draft.outlineLevel}
                    block
                    disabled={disabled}
                    data={outlineOptions}
                    data-testid="text-doc-style-outline-select"
                    onChange={(val) => {
                      if (val !== null) {
                        setDraft((prev) =>
                          prev ? { ...prev, outlineLevel: val } : prev,
                        );
                      }
                    }}
                  />
                </Group>
                <Group gap="sm" grow>
                  <Input
                    label={t["com.myoxus.text-doc.styles.space-before"]()}
                    placeholder="0"
                    value={draft.spaceBeforePt}
                    block
                    disabled={disabled}
                    data-testid="text-doc-style-space-before-input"
                    onChange={(value) => {
                      setDraft((prev) =>
                        prev ? { ...prev, spaceBeforePt: value } : prev,
                      );
                      if (draftError) setDraftError(null);
                    }}
                  />
                  <Input
                    label={t["com.myoxus.text-doc.styles.space-after"]()}
                    placeholder="8"
                    value={draft.spaceAfterPt}
                    block
                    disabled={disabled}
                    data-testid="text-doc-style-space-after-input"
                    onChange={(value) => {
                      setDraft((prev) =>
                        prev ? { ...prev, spaceAfterPt: value } : prev,
                      );
                      if (draftError) setDraftError(null);
                    }}
                  />
                  <Select
                    label={t["com.myoxus.text-doc.ribbon.line-spacing"]()}
                    value={draft.lineSpacing}
                    block
                    disabled={disabled}
                    data={lineSpacingOptions}
                    data-testid="text-doc-style-linespacing-select"
                    onChange={(val) => {
                      if (val !== null) {
                        setDraft((prev) =>
                          prev ? { ...prev, lineSpacing: val } : prev,
                        );
                      }
                    }}
                  />
                </Group>
              </>
            ) : null}

            {draftError ? (
              <SettingsNotice tone="error">{draftError}</SettingsNotice>
            ) : null}

            <Group justify="flex-end" gap="xs">
              <Button
                variant="secondary"
                onClick={() => {
                  setDraft(null);
                  setDraftError(null);
                }}
              >
                {t["Cancel"]()}
              </Button>
              <Button
                variant="primary"
                disabled={disabled}
                data-testid="text-doc-style-save-btn"
                onClick={handleSaveDraft}
              >
                {draft.mode === "create" ? t["Create"]() : t["Save"]()}
              </Button>
            </Group>
          </Stack>
        ) : null}
      </Modal>
    </Stack>
  );
}
