// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  nearestWordHighlightId,
  WORD_HIGHLIGHT_PALETTE,
  type WordHighlightId,
  type WordRgbTuple,
} from "./palettes";
import { sanitizeWordFontName, trySanitizeWordUrl } from "./sanitize";
import type { WordDocCharProps, WordDocParaProps } from "./story-ops";

export interface WordClipboardRun {
  readonly text: string;
  readonly props?: WordDocCharProps;
}

export interface WordClipboardParagraph {
  readonly runs: readonly WordClipboardRun[];
  readonly props?: WordDocParaProps;
  readonly listKind?: "bullet" | "decimal";
  readonly listLevel?: number;
}

export interface WordClipboardSlice {
  readonly paragraphs: readonly WordClipboardParagraph[];
  readonly blockedUrls: number;
  readonly blockedExternalImages: number;
  readonly truncated: boolean;
}

export interface WordClipboardParseOptions {
  readonly maxParagraphs?: number;
  readonly maxChars?: number;
}

const DEFAULT_MAX_PARAGRAPHS = 2000;
const DEFAULT_MAX_CHARS = 512_000;

const SKIPPED_TAGS = new Set([
  "script",
  "style",
  "noscript",
  "iframe",
  "frame",
  "frameset",
  "object",
  "embed",
  "applet",
  "svg",
  "math",
  "link",
  "meta",
  "base",
  "form",
  "input",
  "textarea",
  "select",
  "button",
  "video",
  "audio",
  "source",
  "track",
  "template",
  "portal",
]);

const BLOCK_TAGS = new Set([
  "p",
  "div",
  "blockquote",
  "pre",
  "address",
  "section",
  "article",
  "header",
  "footer",
  "aside",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "li",
  "tr",
]);

const HEADING_STYLE_MAP: Readonly<Record<string, string>> = {
  h1: "Heading1",
  h2: "Heading2",
  h3: "Heading3",
  h4: "Heading4",
  h5: "Heading5",
  h6: "Heading6",
};

const CSS_NAMED_HIGHLIGHT_MAP: ReadonlyMap<string, WordHighlightId> = new Map<
  string,
  WordHighlightId
>([
  ["yellow", "yellow"],
  ["lime", "brightGreen"],
  ["aqua", "turquoise"],
  ["cyan", "turquoise"],
  ["fuchsia", "pink"],
  ["magenta", "pink"],
  ["blue", "blue"],
  ["red", "red"],
  ["navy", "darkBlue"],
  ["teal", "teal"],
  ["green", "green"],
  ["purple", "violet"],
  ["maroon", "darkRed"],
  ["olive", "darkYellow"],
  ["gray", "gray50"],
  ["grey", "gray50"],
  ["silver", "gray25"],
  ["black", "black"],
  ["white", "white"],
]);

const PALETTE_HIGHLIGHT_LOWER_MAP: ReadonlyMap<string, WordHighlightId> =
  new Map(
    WORD_HIGHLIGHT_PALETTE.filter((e) => e.id !== "none").flatMap((entry) => [
      [entry.id.toLowerCase(), entry.id] as const,
      [entry.ooxml.toLowerCase(), entry.id] as const,
    ]),
  );

function parseCssHighlightValue(
  raw: string | undefined,
): WordHighlightId | "clear" | null {
  if (!raw) return null;
  const cleaned = raw
    .replace(/\s*!important\s*$/i, "")
    .trim()
    .toLowerCase();
  if (!cleaned || cleaned === "inherit") return null;
  if (
    cleaned === "none" ||
    cleaned === "transparent" ||
    cleaned === "auto" ||
    cleaned === "initial" ||
    cleaned === "unset"
  ) {
    return "clear";
  }
  const cssNamed = CSS_NAMED_HIGHLIGHT_MAP.get(cleaned);
  if (cssNamed) return cssNamed;
  const paletteNamed = PALETTE_HIGHLIGHT_LOWER_MAP.get(cleaned);
  if (paletteNamed) return paletteNamed;
  const rgb = parseCssColorToRgb(cleaned);
  if (!rgb) return null;
  const hl = nearestWordHighlightId(rgb);
  return hl && hl !== "none" ? hl : null;
}

function parseCssColorToRgb(raw: string | undefined): WordRgbTuple | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (
    !trimmed ||
    trimmed === "transparent" ||
    trimmed === "inherit" ||
    trimmed === "initial"
  ) {
    return null;
  }
  if (trimmed.startsWith("#")) {
    const hex = trimmed.slice(1);
    if (/^[0-9a-fA-F]{6}$/.test(hex)) {
      return [
        Number.parseInt(hex.slice(0, 2), 16),
        Number.parseInt(hex.slice(2, 4), 16),
        Number.parseInt(hex.slice(4, 6), 16),
      ];
    }
    if (/^[0-9a-fA-F]{3}$/.test(hex)) {
      return [
        Number.parseInt(hex[0] + hex[0], 16),
        Number.parseInt(hex[1] + hex[1], 16),
        Number.parseInt(hex[2] + hex[2], 16),
      ];
    }
    return null;
  }
  const rgbMatch =
    /^rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})(?:\s*,\s*([0-9.]+))?\s*\)$/i.exec(
      trimmed,
    );
  if (rgbMatch) {
    if (rgbMatch[4] !== undefined && Number.parseFloat(rgbMatch[4]) === 0) {
      return null;
    }
    const r = Number.parseInt(rgbMatch[1], 10);
    const g = Number.parseInt(rgbMatch[2], 10);
    const b = Number.parseInt(rgbMatch[3], 10);
    if (r <= 255 && g <= 255 && b <= 255) {
      return [r, g, b];
    }
  }
  return null;
}

function parseStyleDeclarations(styleAttr: string | null): Map<string, string> {
  const map = new Map<string, string>();
  if (!styleAttr) return map;
  for (const decl of styleAttr.split(";")) {
    const colon = decl.indexOf(":");
    if (colon <= 0) continue;
    const key = decl.slice(0, colon).trim().toLowerCase();
    const val = decl.slice(colon + 1).trim();
    if (key && val && !val.toLowerCase().includes("url(")) {
      map.set(key, val);
    }
  }
  return map;
}

function parseFontSizePt(raw: string | undefined): number | undefined {
  if (!raw) return undefined;
  const trimmed = raw.trim().toLowerCase();
  const ptMatch = /^([0-9]+(?:\.[0-9]+)?)pt$/.exec(trimmed);
  if (ptMatch) {
    const pt = Number.parseFloat(ptMatch[1]);
    return Number.isFinite(pt) && pt >= 4 && pt <= 400 ? pt : undefined;
  }
  const pxMatch = /^([0-9]+(?:\.[0-9]+)?)px$/.exec(trimmed);
  if (pxMatch) {
    const pt = Number.parseFloat(pxMatch[1]) * 0.75;
    return Number.isFinite(pt) && pt >= 4 && pt <= 400
      ? Math.round(pt * 2) / 2
      : undefined;
  }
  return undefined;
}

function parseFirstSafeFont(raw: string | undefined): string | undefined {
  if (!raw) return undefined;
  for (const candidate of raw.split(",")) {
    const clean = sanitizeWordFontName(candidate);
    if (clean) return clean;
  }
  return undefined;
}

function stripObjectReplacementChar(value: string): string {
  return value.replaceAll("\uFFFC", "");
}

function shallowCharPropsEqual(
  a: WordDocCharProps | undefined,
  b: WordDocCharProps | undefined,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  const keysA = Object.keys(a) as (keyof WordDocCharProps)[];
  const keysB = Object.keys(b) as (keyof WordDocCharProps)[];
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    if (JSON.stringify(a[key]) !== JSON.stringify(b[key])) {
      return false;
    }
  }
  return true;
}

function cleanCharProps(props: WordDocCharProps): WordDocCharProps | undefined {
  const entries = Object.entries(props).filter(([, v]) => v !== undefined);
  return entries.length > 0
    ? (Object.fromEntries(entries) as WordDocCharProps)
    : undefined;
}

/**
 * Parse untrusted HTML clipboard content inside a detached `DOMParser` document
 * using strict element/attribute/URL allowlisting and zero automatic external
 * image fetches.
 */
export function parseSanitizedWordClipboardHtml(
  html: string,
  options: WordClipboardParseOptions = {},
): WordClipboardSlice {
  const maxParagraphs = options.maxParagraphs ?? DEFAULT_MAX_PARAGRAPHS;
  const maxChars = options.maxChars ?? DEFAULT_MAX_CHARS;

  const parser = new DOMParser();
  const doc = parser.parseFromString(html, "text/html");

  const paragraphs: Array<{
    runs: WordClipboardRun[];
    props?: WordDocParaProps;
    listKind?: "bullet" | "decimal";
    listLevel?: number;
  }> = [];
  let blockedUrls = 0;
  let blockedExternalImages = 0;
  let totalChars = 0;
  let truncated = false;

  let currentRuns: WordClipboardRun[] = [];
  let currentProps: WordDocParaProps | undefined;
  let currentListKind: "bullet" | "decimal" | undefined;
  let currentListLevel: number | undefined;

  const flushParagraph = (forceEmpty = false) => {
    if (paragraphs.length >= maxParagraphs) {
      truncated = true;
      currentRuns = [];
      currentProps = undefined;
      currentListKind = undefined;
      currentListLevel = undefined;
      return;
    }
    if (currentRuns.length === 0 && !forceEmpty) {
      currentProps = undefined;
      currentListKind = undefined;
      currentListLevel = undefined;
      return;
    }
    paragraphs.push({
      runs: currentRuns,
      ...(currentProps ? { props: currentProps } : {}),
      ...(currentListKind
        ? { listKind: currentListKind, listLevel: currentListLevel ?? 0 }
        : {}),
    });
    currentRuns = [];
    currentProps = undefined;
    currentListKind = undefined;
    currentListLevel = undefined;
  };

  const appendText = (rawText: string, charProps: WordDocCharProps) => {
    if (truncated) return;
    const text = stripObjectReplacementChar(rawText);
    if (!text) return;
    const remaining = maxChars - totalChars;
    if (remaining <= 0) {
      truncated = true;
      return;
    }
    const sliced = text.length > remaining ? text.slice(0, remaining) : text;
    if (text.length > remaining) truncated = true;
    totalChars += sliced.length;

    const normalizedProps = cleanCharProps(charProps);
    const prev = currentRuns.at(-1);
    if (prev && shallowCharPropsEqual(prev.props, normalizedProps)) {
      currentRuns[currentRuns.length - 1] = {
        text: prev.text + sliced,
        ...(normalizedProps ? { props: normalizedProps } : {}),
      };
    } else {
      currentRuns.push({
        text: sliced,
        ...(normalizedProps ? { props: normalizedProps } : {}),
      });
    }
  };

  interface ListItemContext {
    readonly kind: "bullet" | "decimal";
    readonly level: number;
    emitted: boolean;
  }

  interface TableCellContext {
    hasBlockContent: boolean;
  }

  const walk = (
    node: Node,
    inherited: WordDocCharProps,
    listStack: Array<"bullet" | "decimal">,
    inPre: boolean,
    activeLi: ListItemContext | null = null,
    activeCell: TableCellContext | null = null,
  ) => {
    if (truncated) return;

    if (node.nodeType === 3) {
      const raw = node.textContent ?? "";
      const text = inPre
        ? raw.replace(/\r\n?/g, "\n")
        : raw.replace(/\s+/g, " ");
      if (text) {
        if (
          !inPre &&
          text === " " &&
          (currentRuns.length === 0 || currentRuns.at(-1)?.text.endsWith(" "))
        ) {
          return;
        }
        if (activeLi && currentListKind === undefined) {
          currentListKind = activeLi.kind;
          currentListLevel = activeLi.level;
        }
        if (activeCell) {
          activeCell.hasBlockContent = true;
        }
        appendText(text, inherited);
      }
      return;
    }

    if (node.nodeType !== 1) return;
    const el = node as Element;
    const tag = el.tagName.toLowerCase();

    if (SKIPPED_TAGS.has(tag)) {
      return;
    }

    // Never auto-fetch external images from clipboard HTML.
    if (tag === "img") {
      blockedExternalImages += 1;
      return;
    }

    if (tag === "br") {
      appendText("\n", inherited);
      return;
    }

    if (tag === "ul" || tag === "ol") {
      if (!activeCell) {
        if (activeLi && currentRuns.length > 0) {
          activeLi.emitted = true;
        }
        flushParagraph(false);
      }
      const nextKind: "bullet" | "decimal" =
        tag === "ol" ? "decimal" : "bullet";
      const nextStack = [...listStack, nextKind];
      for (const child of el.childNodes) {
        walk(child, inherited, nextStack, inPre, null, activeCell);
      }
      if (!activeCell) {
        flushParagraph(false);
      }
      return;
    }

    const nextProps: WordDocCharProps = { ...inherited };
    const styles = parseStyleDeclarations(el.getAttribute("style"));

    if (tag === "strong" || tag === "b") nextProps.bold = true;
    if (tag === "em" || tag === "i") nextProps.italic = true;
    if (tag === "u") nextProps.underline = "single";
    if (tag === "s" || tag === "del" || tag === "strike")
      nextProps.strike = true;
    if (tag === "sub") nextProps.vertAlign = "subscript";
    if (tag === "sup") nextProps.vertAlign = "superscript";
    if (tag === "code" || tag === "kbd" || tag === "samp") {
      nextProps.font = "Consolas";
    }

    if (tag === "a") {
      const href = el.getAttribute("href");
      if (href !== null) {
        const safeHref = trySanitizeWordUrl(href);
        if (safeHref) {
          nextProps.link = safeHref;
        } else {
          blockedUrls += 1;
        }
      }
    }

    const fw = styles.get("font-weight")?.toLowerCase();
    if (
      fw === "bold" ||
      fw === "bolder" ||
      (fw && Number.parseInt(fw, 10) >= 600)
    ) {
      nextProps.bold = true;
    } else if (fw === "normal") {
      delete nextProps.bold;
    }
    const fs = styles.get("font-style")?.toLowerCase();
    if (fs === "italic" || fs === "oblique") nextProps.italic = true;
    else if (fs === "normal") delete nextProps.italic;

    const td = (
      styles.get("text-decoration-line") ?? styles.get("text-decoration")
    )?.toLowerCase();
    if (td) {
      if (td.includes("underline")) nextProps.underline = "single";
      if (td.includes("line-through")) nextProps.strike = true;
    }
    const va = styles.get("vertical-align")?.toLowerCase();
    if (va === "sub") nextProps.vertAlign = "subscript";
    else if (va === "super") nextProps.vertAlign = "superscript";

    const colorRgb = parseCssColorToRgb(styles.get("color"));
    if (colorRgb) {
      nextProps.color = { Rgb: [colorRgb[0], colorRgb[1], colorRgb[2]] };
    }
    const explicitHighlight = styles.get("mso-highlight");
    if (explicitHighlight !== undefined) {
      const parsedExplicit = parseCssHighlightValue(explicitHighlight);
      if (parsedExplicit === "clear") {
        delete nextProps.highlight;
      } else if (parsedExplicit) {
        nextProps.highlight = parsedExplicit;
      }
    } else {
      const parsedBg = parseCssHighlightValue(styles.get("background-color"));
      // Ignore generic browser white page background (`rgb(255, 255, 255)` /
      // `white`) on ordinary elements so pasting/dragging from white paper or
      // web pages does not stamp opaque `#FFFFFF` highlight boxes onto runs.
      if (
        parsedBg &&
        parsedBg !== "clear" &&
        (parsedBg !== "white" || tag === "mark")
      ) {
        nextProps.highlight = parsedBg;
      }
    }
    const fontName = parseFirstSafeFont(styles.get("font-family"));
    if (fontName) nextProps.font = fontName;
    const fontSize = parseFontSizePt(styles.get("font-size"));
    if (fontSize !== undefined) nextProps.size = fontSize;

    if (tag === "font") {
      const face = sanitizeWordFontName(el.getAttribute("face") ?? "");
      if (face) nextProps.font = face;
      const col = parseCssColorToRgb(el.getAttribute("color") ?? undefined);
      if (col) nextProps.color = { Rgb: [col[0], col[1], col[2]] };
    }

    const isBlock = BLOCK_TAGS.has(tag);
    let ownLiCtx: ListItemContext | null = null;
    const suppressedBlockFlush = activeCell !== null && tag !== "tr";
    if (isBlock) {
      if (suppressedBlockFlush) {
        if (activeCell.hasBlockContent) {
          appendText("\n", inherited);
          activeCell.hasBlockContent = false;
        }
      } else {
        if (activeLi && currentRuns.length > 0) {
          activeLi.emitted = true;
        }
        flushParagraph(false);
      }
      const headingStyle = HEADING_STYLE_MAP[tag];
      if (headingStyle && !suppressedBlockFlush) {
        currentProps = { style: headingStyle };
      }
      if (tag === "li" && listStack.length > 0 && !suppressedBlockFlush) {
        const kind = listStack[listStack.length - 1];
        const level = Math.min(8, Math.max(0, listStack.length - 1));
        currentListKind = kind;
        currentListLevel = level;
        ownLiCtx = { kind, level, emitted: false };
      } else if (activeLi && !activeLi.emitted && !suppressedBlockFlush) {
        currentListKind = activeLi.kind;
        currentListLevel = activeLi.level;
      }
    }

    const childPre = inPre || tag === "pre";
    const childLiCtx = tag === "li" ? ownLiCtx : isBlock ? null : activeLi;
    if (tag === "tr") {
      let cellIdx = 0;
      for (const child of el.childNodes) {
        if (child.nodeType === 3 && !(child.textContent ?? "").trim()) {
          continue;
        }
        if (
          child.nodeType === 1 &&
          ["td", "th"].includes((child as Element).tagName.toLowerCase())
        ) {
          if (cellIdx > 0) appendText("\t", inherited);
          cellIdx += 1;
          walk(child, nextProps, listStack, childPre, null, {
            hasBlockContent: false,
          });
          continue;
        }
        walk(child, nextProps, listStack, childPre, null, activeCell);
      }
    } else {
      for (const child of el.childNodes) {
        walk(child, nextProps, listStack, childPre, childLiCtx, activeCell);
      }
    }

    if (isBlock && !suppressedBlockFlush) {
      const shouldForceEmpty =
        tag === "p" ||
        Boolean(HEADING_STYLE_MAP[tag]) ||
        (tag === "li" && !(ownLiCtx && ownLiCtx.emitted));
      if (activeLi && (currentRuns.length > 0 || shouldForceEmpty)) {
        activeLi.emitted = true;
      }
      flushParagraph(shouldForceEmpty);
    }
  };

  if (doc.body) {
    for (const child of doc.body.childNodes) {
      walk(child, {}, [], false);
    }
    flushParagraph(false);
  }

  return {
    paragraphs,
    blockedUrls,
    blockedExternalImages,
    truncated,
  };
}

/**
 * Split plain clipboard text into clean paragraphs, stripping U+FFFC.
 */
export function parsePlainTextToWordClipboard(
  text: string,
  options: WordClipboardParseOptions = {},
): WordClipboardSlice {
  const maxParagraphs = options.maxParagraphs ?? DEFAULT_MAX_PARAGRAPHS;
  const maxChars = options.maxChars ?? DEFAULT_MAX_CHARS;
  const clean = stripObjectReplacementChar(text).replace(/\r\n?/g, "\n");
  const lines = clean.split("\n");
  const paragraphs: WordClipboardParagraph[] = [];
  let totalChars = 0;
  let truncated = false;

  for (const line of lines) {
    if (paragraphs.length >= maxParagraphs) {
      truncated = true;
      break;
    }
    const remaining = maxChars - totalChars;
    if (remaining <= 0) {
      truncated = true;
      break;
    }
    const sliced = line.length > remaining ? line.slice(0, remaining) : line;
    if (line.length > remaining) truncated = true;
    totalChars += sliced.length;
    paragraphs.push({
      runs: sliced.length > 0 ? [{ text: sliced }] : [],
    });
  }

  return {
    paragraphs,
    blockedUrls: 0,
    blockedExternalImages: 0,
    truncated,
  };
}
