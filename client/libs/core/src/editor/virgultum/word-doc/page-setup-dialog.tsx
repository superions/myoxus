// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  Button,
  Checkbox,
  Divider,
  Group,
  Input,
  Modal,
  MyoxusText,
  Select,
  SettingsNotice,
  Stack,
} from "@myoxus/ui-facade";
import {
  DEFAULT_WORD_THEME_COLORS,
  getWordDocMeta,
  rgbToHex,
  toPlainObject,
  type WordDocSession,
  type WordRgbTuple,
  type WordThemeColorSlot,
} from "@virgultum/content/word-doc";
import {
  DEFAULT_WORD_SECTION_PROPS,
  getSectionByIndex,
  updateSectionPageSetup,
  WORD_DOC_PAPER_SIZES,
  type WordDocLineNumberRestart,
  type WordDocPageSetupPatch,
  type WordDocPageVAlign,
  type WordDocPaperPresetName,
  type WordDocSectionModel,
  type WordDocSectionStart,
} from "@virgultum/content/word-doc/section-ops";
import {
  isBorderDrawn,
  type WordDocBorder,
  type WordDocBorders,
  type WordDocBorderStyle,
} from "@virgultum/content/word-doc/styles-ops";
import {
  type CSSProperties,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;
type PageBorderPreset = "none" | "box" | "topBottom";
type EditableBorderStyle = "single" | "double" | "dashed" | "dotted" | "thick";

const PT_PER_CM = 72 / 2.54;
const PT_PER_IN = 72;
const CUSTOM_PAPER_VALUE = "__custom__";
const PAPER_PRESET_NAMES = Object.keys(
  WORD_DOC_PAPER_SIZES,
) as WordDocPaperPresetName[];
const NON_NEG_DECIMAL_RE = /^\d+(?:[.,]\d+)?$/;
const POS_INT_RE = /^\d+$/;

export interface WordDocPageSetupDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly session: WordDocSession;
  readonly sectionIndex: number;
  readonly readonly: boolean;
  readonly onRestoreEditorFocus?: () => void;
}

interface InitialSnapshot {
  readonly sec: WordDocSectionModel;
  readonly widthStr: string;
  readonly heightStr: string;
  readonly marginTopStr: string;
  readonly marginBottomStr: string;
  readonly marginLeftStr: string;
  readonly marginRightStr: string;
  readonly gutterStr: string;
  readonly headerStr: string;
  readonly footerStr: string;
  readonly colSpaceStr: string;
  readonly borderSpace: number;
}

function detectPaperPreset(
  pageW: number,
  pageH: number,
): WordDocPaperPresetName | typeof CUSTOM_PAPER_VALUE {
  const shortSide = Math.min(pageW, pageH);
  const longSide = Math.max(pageW, pageH);
  for (const name of PAPER_PRESET_NAMES) {
    const [w, h] = WORD_DOC_PAPER_SIZES[name];
    if (Math.abs(shortSide - w) < 2 && Math.abs(longSide - h) < 2) {
      return name;
    }
  }
  return CUSTOM_PAPER_VALUE;
}

function detectBorderPreset(
  borders: WordDocBorders | null | undefined,
): PageBorderPreset {
  if (!borders) return "none";
  const top = isBorderDrawn(borders.top);
  const bottom = isBorderDrawn(borders.bottom);
  const left = isBorderDrawn(borders.left);
  const right = isBorderDrawn(borders.right);
  if (top && bottom && left && right) return "box";
  if (top && bottom && !left && !right) return "topBottom";
  if (top || bottom || left || right) return "box";
  return "none";
}

function firstDrawnBorder(
  borders: WordDocBorders | null | undefined,
): WordDocBorder | undefined {
  if (!borders) return undefined;
  for (const edge of [
    borders.top,
    borders.bottom,
    borders.left,
    borders.right,
  ]) {
    if (isBorderDrawn(edge)) return edge;
  }
  return undefined;
}

function isSameRgb(
  a: readonly [number, number, number],
  b: WordRgbTuple,
): boolean {
  return a[0] === b[0] && a[1] === b[1] && a[2] === b[2];
}

function resolveColorSlot(
  rgb: readonly [number, number, number] | null | undefined,
): WordThemeColorSlot | null {
  if (!rgb) return DEFAULT_WORD_THEME_COLORS[0]?.slot ?? null;
  const hit = DEFAULT_WORD_THEME_COLORS.find((entry) =>
    isSameRgb(rgb, entry.rgb),
  );
  return hit?.slot ?? null;
}

function parseStrictNonNegDecimal(raw: string): number | null {
  const trimmed = raw.trim();
  if (!NON_NEG_DECIMAL_RE.test(trimmed)) return null;
  const parsed = Number(trimmed.replace(",", "."));
  return Number.isFinite(parsed) ? parsed : null;
}

function parseStrictPosInt(raw: string): number | null {
  const trimmed = raw.trim();
  if (!POS_INT_RE.test(trimmed)) return null;
  const parsed = Number(trimmed);
  return Number.isSafeInteger(parsed) && parsed >= 1 ? parsed : null;
}

/**
 * Full Page Setup dialog for the active WordCraft section (`WD-07c`):
 * paper size/custom dimensions, orientation, margins/gutter/mirror margins,
 * header/footer distance, columns, section start, vertical alignment, line
 * numbering, and page borders. Preserves exact `pt` values and imported custom
 * borders/line-number distances when untouched.
 */
export function WordDocPageSetupDialog({
  open,
  onOpenChange,
  session,
  sectionIndex,
  readonly,
  onRestoreEditorFocus,
}: WordDocPageSetupDialogProps) {
  const t = useI18n();
  const disabled = readonly || session.readonly;
  const useInches = t.language.toLowerCase().startsWith("en-us");
  const ptPerUnit = useInches ? PT_PER_IN : PT_PER_CM;
  const unitLabel = useInches ? "in" : "cm";

  const numberFormatter = useMemo(
    () =>
      new Intl.NumberFormat(t.language, {
        minimumFractionDigits: 2,
        maximumFractionDigits: 2,
        useGrouping: false,
      }),
    [t.language],
  );

  const ptFormatter = useMemo(
    () =>
      new Intl.NumberFormat(t.language, {
        minimumFractionDigits: 0,
        maximumFractionDigits: 2,
        useGrouping: false,
      }),
    [t.language],
  );

  const fmtUnit = useCallback(
    (pt: number) => numberFormatter.format(pt / ptPerUnit),
    [numberFormatter, ptPerUnit],
  );

  const initialRef = useRef<InitialSnapshot | null>(null);
  const [paperPreset, setPaperPreset] = useState<string>("A4");
  const [landscape, setLandscape] = useState(false);
  const [widthInput, setWidthInput] = useState("");
  const [heightInput, setHeightInput] = useState("");
  const [marginTop, setMarginTop] = useState("");
  const [marginBottom, setMarginBottom] = useState("");
  const [marginLeft, setMarginLeft] = useState("");
  const [marginRight, setMarginRight] = useState("");
  const [gutterInput, setGutterInput] = useState("");
  const [headerDist, setHeaderDist] = useState("");
  const [footerDist, setFooterDist] = useState("");
  const [mirrorMargins, setMirrorMargins] = useState(false);
  const [gutterAtTop, setGutterAtTop] = useState(false);
  const [sectionStart, setSectionStart] =
    useState<WordDocSectionStart>("nextPage");
  const [valign, setValign] = useState<WordDocPageVAlign>("top");
  const [colCount, setColCount] = useState("1");
  const [colSpace, setColSpace] = useState("");
  const [colSeparator, setColSeparator] = useState(false);
  const [lineNumMode, setLineNumMode] = useState<
    "none" | WordDocLineNumberRestart
  >("none");
  const [lineNumStart, setLineNumStart] = useState("1");
  const [lineNumCountBy, setLineNumCountBy] = useState("1");
  const [borderPreset, setBorderPreset] = useState<PageBorderPreset>("none");
  const [borderStyle, setBorderStyle] = useState<EditableBorderStyle>("single");
  const [borderWidthPt, setBorderWidthPt] = useState("1");
  const [borderRgb, setBorderRgb] = useState<[number, number, number]>([
    0, 0, 0,
  ]);
  const [borderColorSlot, setBorderColorSlot] =
    useState<WordThemeColorSlot | null>("dk1");
  const [bordersTouched, setBordersTouched] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const clearError = useCallback(() => {
    setErrorMsg((prev) => (prev ? null : prev));
  }, []);

  const closeAndRestoreFocus = useCallback(() => {
    onOpenChange(false);
    onRestoreEditorFocus?.();
  }, [onOpenChange, onRestoreEditorFocus]);

  useEffect(() => {
    if (!open) return;
    const sec: WordDocSectionModel = structuredClone(
      getSectionByIndex(session.ydoc, sectionIndex)?.props ??
        DEFAULT_WORD_SECTION_PROPS,
    );
    const meta = getWordDocMeta(session.ydoc);
    const settings = toPlainObject(meta?.get("settings")) ?? {};

    const widthStr = fmtUnit(sec.pageW);
    const heightStr = fmtUnit(sec.pageH);
    const marginTopStr = fmtUnit(sec.marginTop);
    const marginBottomStr = fmtUnit(sec.marginBottom);
    const marginLeftStr = fmtUnit(sec.marginLeft);
    const marginRightStr = fmtUnit(sec.marginRight);
    const gutterStr = fmtUnit(sec.gutter);
    const headerStr = fmtUnit(sec.header);
    const footerStr = fmtUnit(sec.footer);
    const colSpaceStr = fmtUnit(sec.columns.space);
    const sampleEdge = firstDrawnBorder(sec.pageBorders);

    initialRef.current = {
      sec,
      widthStr,
      heightStr,
      marginTopStr,
      marginBottomStr,
      marginLeftStr,
      marginRightStr,
      gutterStr,
      headerStr,
      footerStr,
      colSpaceStr,
      borderSpace:
        sampleEdge && Number.isFinite(sampleEdge.space) ? sampleEdge.space : 24,
    };

    setPaperPreset(detectPaperPreset(sec.pageW, sec.pageH));
    setLandscape(Boolean(sec.landscape));
    setWidthInput(widthStr);
    setHeightInput(heightStr);
    setMarginTop(marginTopStr);
    setMarginBottom(marginBottomStr);
    setMarginLeft(marginLeftStr);
    setMarginRight(marginRightStr);
    setGutterInput(gutterStr);
    setHeaderDist(headerStr);
    setFooterDist(footerStr);
    setMirrorMargins(Boolean(settings.mirrorMargins));
    setGutterAtTop(Boolean(settings.gutterAtTop));
    setSectionStart(sec.start);
    setValign(sec.valign);
    setColCount(String(sec.columns.count));
    setColSpace(colSpaceStr);
    setColSeparator(Boolean(sec.columns.separator));
    if (sec.lineNumbers) {
      setLineNumMode(sec.lineNumbers.restart);
      setLineNumStart(String(sec.lineNumbers.start));
      setLineNumCountBy(String(sec.lineNumbers.countBy));
    } else {
      setLineNumMode("none");
      setLineNumStart("1");
      setLineNumCountBy("1");
    }

    setBorderPreset(detectBorderPreset(sec.pageBorders));
    const sampleStyle = sampleEdge?.style;
    if (
      sampleStyle === "single" ||
      sampleStyle === "double" ||
      sampleStyle === "dashed" ||
      sampleStyle === "dotted" ||
      sampleStyle === "thick"
    ) {
      setBorderStyle(sampleStyle);
    } else {
      setBorderStyle("single");
    }
    setBorderWidthPt(
      sampleEdge && Number.isFinite(sampleEdge.width) && sampleEdge.width > 0
        ? ptFormatter.format(sampleEdge.width)
        : ptFormatter.format(1),
    );
    const edgeColor: [number, number, number] = sampleEdge?.color
      ? [sampleEdge.color[0], sampleEdge.color[1], sampleEdge.color[2]]
      : [0, 0, 0];
    setBorderRgb(edgeColor);
    setBorderColorSlot(resolveColorSlot(edgeColor));
    setBordersTouched(false);
    setErrorMsg(null);
  }, [fmtUnit, open, ptFormatter, sectionIndex, session]);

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

  const paperOptions = useMemo(
    () => [
      ...PAPER_PRESET_NAMES.map((name) => ({ value: name, label: name })),
      {
        value: CUSTOM_PAPER_VALUE,
        label: t["com.myoxus.word-doc.layout.page-setup.custom-size"](),
      },
    ],
    [t],
  );

  const handlePaperPresetChange = useCallback(
    (next: string | null) => {
      if (!next) return;
      setPaperPreset(next);
      if (next !== CUSTOM_PAPER_VALUE) {
        const dims = WORD_DOC_PAPER_SIZES[next as WordDocPaperPresetName];
        if (dims) {
          const [w, h] = dims;
          setWidthInput(fmtUnit(landscape ? Math.max(w, h) : Math.min(w, h)));
          setHeightInput(fmtUnit(landscape ? Math.min(w, h) : Math.max(w, h)));
        }
      }
      clearError();
    },
    [clearError, fmtUnit, landscape],
  );

  const handleOrientationChange = useCallback(
    (next: string | null) => {
      if (next !== "portrait" && next !== "landscape") return;
      const nextLandscape = next === "landscape";
      if (nextLandscape !== landscape) {
        setLandscape(nextLandscape);
        setWidthInput(heightInput);
        setHeightInput(widthInput);
      }
      clearError();
    },
    [clearError, heightInput, landscape, widthInput],
  );

  const resolvePt = useCallback(
    (input: string, initialStr: string, originalPt: number): number | null => {
      if (input === initialStr) return originalPt;
      const parsed = parseStrictNonNegDecimal(input);
      return parsed === null ? null : parsed * ptPerUnit;
    },
    [ptPerUnit],
  );

  const handleSave = useCallback(() => {
    if (disabled) return;
    const init = initialRef.current;
    const baseSec = init?.sec ?? DEFAULT_WORD_SECTION_PROPS;

    const pageW = resolvePt(widthInput, init?.widthStr ?? "", baseSec.pageW);
    const pageH = resolvePt(heightInput, init?.heightStr ?? "", baseSec.pageH);
    const mTop = resolvePt(
      marginTop,
      init?.marginTopStr ?? "",
      baseSec.marginTop,
    );
    const mBottom = resolvePt(
      marginBottom,
      init?.marginBottomStr ?? "",
      baseSec.marginBottom,
    );
    const mLeft = resolvePt(
      marginLeft,
      init?.marginLeftStr ?? "",
      baseSec.marginLeft,
    );
    const mRight = resolvePt(
      marginRight,
      init?.marginRightStr ?? "",
      baseSec.marginRight,
    );
    const gutter = resolvePt(
      gutterInput,
      init?.gutterStr ?? "",
      baseSec.gutter,
    );
    const header = resolvePt(headerDist, init?.headerStr ?? "", baseSec.header);
    const footer = resolvePt(footerDist, init?.footerStr ?? "", baseSec.footer);
    const cSpace = resolvePt(
      colSpace,
      init?.colSpaceStr ?? "",
      baseSec.columns.space,
    );
    const columnsCount = parseStrictPosInt(colCount);

    if (
      pageW === null ||
      pageH === null ||
      mTop === null ||
      mBottom === null ||
      mLeft === null ||
      mRight === null ||
      gutter === null ||
      header === null ||
      footer === null ||
      cSpace === null ||
      columnsCount === null
    ) {
      setErrorMsg(
        t["com.myoxus.word-doc.layout.page-setup.invalid-dimensions"](),
      );
      return;
    }

    // Validate hidden conditional sections ONLY when active.
    let parsedLineStart = 1;
    let parsedLineStep = 1;
    if (lineNumMode !== "none") {
      const s = parseStrictPosInt(lineNumStart);
      const step = parseStrictPosInt(lineNumCountBy);
      if (s === null || step === null || s > 32767 || step > 100) {
        setErrorMsg(
          t["com.myoxus.word-doc.layout.page-setup.invalid-dimensions"](),
        );
        return;
      }
      parsedLineStart = s;
      parsedLineStep = step;
    }

    let parsedBorderW = 1;
    if (bordersTouched && borderPreset !== "none") {
      const bw = parseStrictNonNegDecimal(borderWidthPt);
      if (bw === null || bw < 0.25 || bw > 12) {
        setErrorMsg(
          t["com.myoxus.word-doc.layout.page-setup.invalid-dimensions"](),
        );
        return;
      }
      parsedBorderW = bw;
    }

    // Align effective dimensions with section-ops.ts so custom width/height are
    // never silently swapped against the margin bounds checked here.
    const dimsEdited =
      widthInput !== (init?.widthStr ?? "") ||
      heightInput !== (init?.heightStr ?? "") ||
      landscape !== baseSec.landscape;
    const effectiveLandscape =
      paperPreset === CUSTOM_PAPER_VALUE && dimsEdited && pageW !== pageH
        ? pageW > pageH
        : landscape;

    const horizUsed = mLeft + mRight + (gutterAtTop ? 0 : gutter);
    const vertUsed = mTop + mBottom + (gutterAtTop ? gutter : 0);

    if (
      pageW < 72 ||
      pageW > 4000 ||
      pageH < 72 ||
      pageH > 4000 ||
      mTop < 0 ||
      mBottom < 0 ||
      mLeft < 0 ||
      mRight < 0 ||
      gutter < 0 ||
      header < 0 ||
      footer < 0 ||
      header >= pageH ||
      footer >= pageH ||
      cSpace < 0 ||
      horizUsed >= pageW - 36 ||
      vertUsed >= pageH - 36 ||
      columnsCount < 1 ||
      columnsCount > 45
    ) {
      setErrorMsg(
        t["com.myoxus.word-doc.layout.page-setup.invalid-dimensions"](),
      );
      return;
    }

    let pageBordersPatch: WordDocBorders | null | undefined;
    if (bordersTouched) {
      if (borderPreset === "none") {
        pageBordersPatch = null;
      } else {
        const edge: WordDocBorder = {
          style: borderStyle as WordDocBorderStyle,
          width: parsedBorderW,
          color: [borderRgb[0], borderRgb[1], borderRgb[2]],
          space: init?.borderSpace ?? 24,
        };
        pageBordersPatch =
          borderPreset === "box"
            ? { top: edge, right: edge, bottom: edge, left: edge }
            : { top: edge, bottom: edge };
      }
    }

    const patch: WordDocPageSetupPatch = {
      start: sectionStart,
      ...(dimsEdited
        ? paperPreset !== CUSTOM_PAPER_VALUE
          ? {
              paperSize: paperPreset as WordDocPaperPresetName,
              landscape: effectiveLandscape,
            }
          : {
              paperSize: { widthPt: pageW, heightPt: pageH },
              landscape: effectiveLandscape,
            }
        : {}),
      marginTop: mTop,
      marginBottom: mBottom,
      marginLeft: mLeft,
      marginRight: mRight,
      gutter,
      header,
      footer,
      mirrorMargins,
      gutterAtTop,
      valign,
      columns: {
        count: columnsCount,
        space: cSpace,
        separator: columnsCount >= 2 ? colSeparator : false,
      },
      lineNumbers:
        lineNumMode === "none"
          ? null
          : {
              restart: lineNumMode,
              start: parsedLineStart,
              countBy: parsedLineStep,
              distance: baseSec.lineNumbers?.distance ?? 0,
            },
      ...(bordersTouched ? { pageBorders: pageBordersPatch } : {}),
    };

    updateSectionPageSetup(
      session.ydoc,
      sectionIndex,
      patch,
      session.localOrigin,
    );
    closeAndRestoreFocus();
  }, [
    borderPreset,
    borderRgb,
    borderStyle,
    borderWidthPt,
    bordersTouched,
    closeAndRestoreFocus,
    colCount,
    colSeparator,
    colSpace,
    disabled,
    footerDist,
    gutterAtTop,
    gutterInput,
    headerDist,
    heightInput,
    landscape,
    lineNumCountBy,
    lineNumMode,
    lineNumStart,
    marginBottom,
    marginLeft,
    marginRight,
    marginTop,
    mirrorMargins,
    paperPreset,
    resolvePt,
    sectionIndex,
    sectionStart,
    session,
    t,
    valign,
    widthInput,
  ]);

  const parsedColCountPreview = parseStrictPosInt(colCount) ?? 1;

  return (
    <Modal
      open={open}
      scrollable
      returnFocus={false}
      onOpenChange={(next) => {
        if (!next) closeAndRestoreFocus();
      }}
      title={t["com.myoxus.word-doc.layout.page-setup.title"]({
        index: String(sectionIndex + 1),
      })}
      contentOptions={{ "data-testid": "word-doc-page-setup-dialog" }}
    >
      <Stack gap="sm">
        {/* Paper size & orientation */}
        <Group gap="sm" grow>
          <Select
            label={t["com.myoxus.word-doc.layout.size.label"]()}
            value={paperPreset}
            block
            disabled={disabled}
            data={paperOptions}
            data-testid="word-doc-ps-paper-select"
            onChange={handlePaperPresetChange}
          />
          <Select
            label={t["com.myoxus.word-doc.layout.orientation.label"]()}
            value={landscape ? "landscape" : "portrait"}
            block
            disabled={disabled}
            data={[
              {
                value: "portrait",
                label: t["com.myoxus.word-doc.layout.orientation.portrait"](),
              },
              {
                value: "landscape",
                label: t["com.myoxus.word-doc.layout.orientation.landscape"](),
              },
            ]}
            data-testid="word-doc-ps-orientation-select"
            onChange={handleOrientationChange}
          />
        </Group>

        <Group gap="sm" grow>
          <Input
            label={t["com.myoxus.word-doc.layout.page-setup.width"]({
              unit: unitLabel,
            })}
            value={widthInput}
            block
            disabled={disabled}
            data-testid="word-doc-ps-width-input"
            onChange={(v) => {
              setWidthInput(v);
              setPaperPreset(CUSTOM_PAPER_VALUE);
              const w = parseStrictNonNegDecimal(v);
              const h = parseStrictNonNegDecimal(heightInput);
              if (w !== null && h !== null && w !== h) {
                setLandscape(w > h);
              }
              clearError();
            }}
          />
          <Input
            label={t["com.myoxus.word-doc.layout.page-setup.height"]({
              unit: unitLabel,
            })}
            value={heightInput}
            block
            disabled={disabled}
            data-testid="word-doc-ps-height-input"
            onChange={(v) => {
              setHeightInput(v);
              setPaperPreset(CUSTOM_PAPER_VALUE);
              const w = parseStrictNonNegDecimal(widthInput);
              const h = parseStrictNonNegDecimal(v);
              if (w !== null && h !== null && w !== h) {
                setLandscape(w > h);
              }
              clearError();
            }}
          />
        </Group>

        <Divider />

        {/* Margins & Gutter */}
        <Group gap="sm" grow>
          <Input
            label={t["com.myoxus.word-doc.layout.page-setup.top"]({
              unit: unitLabel,
            })}
            value={marginTop}
            block
            disabled={disabled}
            data-testid="word-doc-ps-margin-top"
            onChange={(v) => {
              setMarginTop(v);
              clearError();
            }}
          />
          <Input
            label={t["com.myoxus.word-doc.layout.page-setup.bottom"]({
              unit: unitLabel,
            })}
            value={marginBottom}
            block
            disabled={disabled}
            data-testid="word-doc-ps-margin-bottom"
            onChange={(v) => {
              setMarginBottom(v);
              clearError();
            }}
          />
          <Input
            label={t["com.myoxus.word-doc.layout.page-setup.left"]({
              unit: unitLabel,
            })}
            value={marginLeft}
            block
            disabled={disabled}
            data-testid="word-doc-ps-margin-left"
            onChange={(v) => {
              setMarginLeft(v);
              clearError();
            }}
          />
          <Input
            label={t["com.myoxus.word-doc.layout.page-setup.right"]({
              unit: unitLabel,
            })}
            value={marginRight}
            block
            disabled={disabled}
            data-testid="word-doc-ps-margin-right"
            onChange={(v) => {
              setMarginRight(v);
              clearError();
            }}
          />
        </Group>

        <Group gap="sm" grow>
          <Input
            label={t["com.myoxus.word-doc.layout.page-setup.gutter"]({
              unit: unitLabel,
            })}
            value={gutterInput}
            block
            disabled={disabled}
            data-testid="word-doc-ps-gutter"
            onChange={(v) => {
              setGutterInput(v);
              clearError();
            }}
          />
          <Input
            label={t["com.myoxus.word-doc.layout.page-setup.header-dist"]({
              unit: unitLabel,
            })}
            value={headerDist}
            block
            disabled={disabled}
            onChange={(v) => {
              setHeaderDist(v);
              clearError();
            }}
          />
          <Input
            label={t["com.myoxus.word-doc.layout.page-setup.footer-dist"]({
              unit: unitLabel,
            })}
            value={footerDist}
            block
            disabled={disabled}
            onChange={(v) => {
              setFooterDist(v);
              clearError();
            }}
          />
        </Group>

        <Group gap="md" wrap="wrap">
          <Checkbox
            checked={mirrorMargins}
            disabled={disabled}
            label={t["com.myoxus.word-doc.layout.page-setup.mirror-margins"]()}
            data-testid="word-doc-ps-mirror-margins"
            onChange={(_ev, checked) => setMirrorMargins(checked)}
          />
          <Checkbox
            checked={gutterAtTop}
            disabled={disabled}
            label={t["com.myoxus.word-doc.layout.page-setup.gutter-top"]()}
            data-testid="word-doc-ps-gutter-top"
            onChange={(_ev, checked) => {
              setGutterAtTop(checked);
              clearError();
            }}
          />
        </Group>

        <Divider />

        {/* Section start, vertical alignment & columns */}
        <Group gap="sm" grow>
          <Select
            label={t["com.myoxus.word-doc.layout.page-setup.section-start"]()}
            value={sectionStart}
            block
            disabled={disabled}
            data={[
              {
                value: "nextPage",
                label:
                  t["com.myoxus.word-doc.layout.page-setup.start-next-page"](),
              },
              {
                value: "continuous",
                label:
                  t["com.myoxus.word-doc.layout.page-setup.start-continuous"](),
              },
              {
                value: "evenPage",
                label: t["com.myoxus.word-doc.layout.page-setup.start-even"](),
              },
              {
                value: "oddPage",
                label: t["com.myoxus.word-doc.layout.page-setup.start-odd"](),
              },
              {
                value: "nextColumn",
                label:
                  t["com.myoxus.word-doc.layout.page-setup.start-column"](),
              },
            ]}
            onChange={(val) => {
              if (val) setSectionStart(val as WordDocSectionStart);
            }}
          />
          <Select
            label={t["com.myoxus.word-doc.layout.page-setup.valign"]()}
            value={valign}
            block
            disabled={disabled}
            data={[
              {
                value: "top",
                label: t["com.myoxus.word-doc.layout.page-setup.valign-top"](),
              },
              {
                value: "center",
                label:
                  t["com.myoxus.word-doc.layout.page-setup.valign-center"](),
              },
              {
                value: "justify",
                label:
                  t["com.myoxus.word-doc.layout.page-setup.valign-justify"](),
              },
              {
                value: "bottom",
                label:
                  t["com.myoxus.word-doc.layout.page-setup.valign-bottom"](),
              },
            ]}
            data-testid="word-doc-ps-valign-select"
            onChange={(val) => {
              if (val) setValign(val as WordDocPageVAlign);
            }}
          />
        </Group>

        <Group gap="sm" grow align="flex-end">
          <Input
            label={t["com.myoxus.word-doc.layout.columns.label"]()}
            value={colCount}
            block
            disabled={disabled}
            data-testid="word-doc-ps-cols-input"
            onChange={(v) => {
              setColCount(v);
              clearError();
            }}
          />
          <Input
            label={t["com.myoxus.word-doc.layout.columns.gap"]({
              unit: unitLabel,
            })}
            value={colSpace}
            block
            disabled={disabled}
            onChange={(v) => {
              setColSpace(v);
              clearError();
            }}
          />
          <Checkbox
            checked={parsedColCountPreview >= 2 ? colSeparator : false}
            disabled={disabled || parsedColCountPreview < 2}
            label={t["com.myoxus.word-doc.layout.columns.separator"]()}
            data-testid="word-doc-ps-col-separator"
            onChange={(_ev, checked) => setColSeparator(checked)}
          />
        </Group>

        <Divider />

        {/* Line numbering */}
        <Group gap="sm" grow>
          <Select
            label={t["com.myoxus.word-doc.layout.line-numbers.label"]()}
            value={lineNumMode}
            block
            disabled={disabled}
            data={[
              {
                value: "none",
                label: t["com.myoxus.word-doc.layout.line-numbers.none"](),
              },
              {
                value: "continuous",
                label:
                  t["com.myoxus.word-doc.layout.line-numbers.continuous"](),
              },
              {
                value: "page",
                label:
                  t["com.myoxus.word-doc.layout.line-numbers.restart-page"](),
              },
              {
                value: "section",
                label:
                  t[
                    "com.myoxus.word-doc.layout.line-numbers.restart-section"
                  ](),
              },
            ]}
            data-testid="word-doc-ps-linenum-select"
            onChange={(val) => {
              if (val) {
                setLineNumMode(val as "none" | WordDocLineNumberRestart);
                clearError();
              }
            }}
          />
          {lineNumMode !== "none" ? (
            <>
              <Input
                label={t["com.myoxus.word-doc.layout.line-numbers.start-at"]()}
                value={lineNumStart}
                block
                disabled={disabled}
                onChange={(v) => {
                  setLineNumStart(v);
                  clearError();
                }}
              />
              <Input
                label={t["com.myoxus.word-doc.layout.line-numbers.count-by"]()}
                value={lineNumCountBy}
                block
                disabled={disabled}
                onChange={(v) => {
                  setLineNumCountBy(v);
                  clearError();
                }}
              />
            </>
          ) : null}
        </Group>

        <Divider />

        {/* Page borders */}
        <Group gap="sm" grow>
          <Select
            label={t["com.myoxus.word-doc.layout.page-borders.label"]()}
            value={borderPreset}
            block
            disabled={disabled}
            data={[
              {
                value: "none",
                label: t["com.myoxus.word-doc.layout.page-borders.none"](),
              },
              {
                value: "box",
                label: t["com.myoxus.word-doc.layout.page-borders.box"](),
              },
              {
                value: "topBottom",
                label:
                  t["com.myoxus.word-doc.layout.page-borders.top-bottom"](),
              },
            ]}
            data-testid="word-doc-ps-border-preset"
            onChange={(val) => {
              if (val) {
                setBorderPreset(val as PageBorderPreset);
                setBordersTouched(true);
                clearError();
              }
            }}
          />
          {borderPreset !== "none" ? (
            <>
              <Select
                label={t["com.myoxus.word-doc.layout.page-borders.style"]()}
                value={borderStyle}
                block
                disabled={disabled}
                data={[
                  {
                    value: "single",
                    label: t["com.myoxus.word-doc.ribbon.underline.single"](),
                  },
                  {
                    value: "double",
                    label: t["com.myoxus.word-doc.ribbon.underline.double"](),
                  },
                  {
                    value: "dashed",
                    label: t["com.myoxus.word-doc.ribbon.underline.dash"](),
                  },
                  {
                    value: "dotted",
                    label: t["com.myoxus.word-doc.ribbon.underline.dotted"](),
                  },
                  {
                    value: "thick",
                    label: t["com.myoxus.word-doc.ribbon.underline.thick"](),
                  },
                ]}
                onChange={(val) => {
                  if (val) {
                    setBorderStyle(val as EditableBorderStyle);
                    setBordersTouched(true);
                  }
                }}
              />
              <Input
                label={t["com.myoxus.word-doc.layout.page-borders.width"]()}
                value={borderWidthPt}
                block
                disabled={disabled}
                onChange={(v) => {
                  setBorderWidthPt(v);
                  setBordersTouched(true);
                  clearError();
                }}
              />
            </>
          ) : null}
        </Group>

        {borderPreset !== "none" ? (
          <Stack gap="2xs">
            <MyoxusText typographySlot="label-compact" tone="secondary">
              {t["com.myoxus.word-doc.layout.page-borders.color"]()}
            </MyoxusText>
            <div className="word-doc-color-row">
              {DEFAULT_WORD_THEME_COLORS.map((entry) => {
                const isSelected = borderColorSlot === entry.slot;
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
                const label = themeSlotLabels[entry.slot];
                return (
                  <button
                    key={entry.slot}
                    type="button"
                    disabled={disabled}
                    className="word-doc-color-swatch"
                    style={swatchStyle}
                    title={label}
                    aria-label={label}
                    aria-pressed={isSelected}
                    onClick={() => {
                      setBorderRgb([entry.rgb[0], entry.rgb[1], entry.rgb[2]]);
                      setBorderColorSlot(entry.slot);
                      setBordersTouched(true);
                    }}
                  />
                );
              })}
            </div>
          </Stack>
        ) : null}

        {errorMsg ? (
          <SettingsNotice tone="error">{errorMsg}</SettingsNotice>
        ) : null}

        <Group justify="flex-end" gap="xs">
          <Button variant="secondary" onClick={closeAndRestoreFocus}>
            {t["Cancel"]()}
          </Button>
          <Button
            variant="primary"
            disabled={disabled}
            data-testid="word-doc-ps-save-btn"
            onClick={handleSave}
          >
            {t["Apply"]()}
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}
