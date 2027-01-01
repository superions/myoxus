// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocMarkupViewMode } from "@myoxus/core/modules/word-doc/api";
import { useI18n } from "@myoxus/i18n";
import { notify } from "@myoxus/ui-facade";
import {
  applyWordColorTintShade,
  attachRelPosToSelection,
  clampUtf16Offset,
  DEFAULT_WORD_THEME_COLORS,
  formatCssFontFamily,
  getParagraphDelta,
  getParagraphYText,
  getWordDocMeta,
  getWordDocObjects,
  isCollapsedWordSelection,
  listOrderedStoryBlocks,
  normalizeTextSelectionOrder,
  resolveParagraphRelPos,
  resolveWordTextColorCss,
  rgbToHex,
  sanitizeWordBcp47Lang,
  toPlainObject,
  trySanitizeWordUrl,
  type WordDocBlock,
  type WordDocCharProps,
  type WordDocInlineObject,
  type WordDocParaBlock,
  type WordDocRemotePeerSelection,
  type WordDocSelection,
  type WordDocSession,
  type WordDocTextDeltaOp,
  type WordDocTextSelection,
  type WordUnderlineStyle,
} from "@virgultum/content/word-doc";
import {
  listWordFields,
  toggleFieldCodeView,
} from "@virgultum/content/word-doc/fields-ops";
import {
  canEditControlContent,
  checkControlRangeEditability,
  deleteContentControl,
  deleteWordShape,
  listContentControls,
  prepareEditableControlForDirectTyping,
  type WordDocControlRange,
} from "@virgultum/content/word-doc/objects-ops";
import {
  getWordDocStyleSheet,
  isBorderDrawn,
  resolveEffectiveCharProps,
  resolveEffectiveParaProps,
  type WordDocBorder,
  type WordDocResolvedChar,
  type WordDocStyleSheet,
} from "@virgultum/content/word-doc/styles-ops";
import {
  type ClipboardEvent as ReactClipboardEvent,
  type CSSProperties,
  type DragEvent as ReactDragEvent,
  Fragment,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type * as Y from "yjs";

import { renderWordDocInlineObject, WordDocTableView } from "./node-renderers";
import { openSafeWordDrawingLink } from "./node-renderers/image-view";
import {
  deleteTextSelectionInSession,
  getResolvedTypingAttrsAt,
  serializeSelectionForClipboard,
  toggleWordQuickMark,
} from "./selection-ops";
import { applyCommentStoryDecorations } from "./story-decorations/comments";
import { applyFindReplaceStoryDecorations } from "./story-decorations/find-replace";
import { applyRevisionStoryDecorations } from "./story-decorations/revisions";

const PX_TO_PT = 72 / 96;
const EMBED_SENTINEL = "\uFFFC";
const COMPOSITION_DEDUP_WINDOW_MS = 50;

function findInlineEmbedObjIdAt(
  ytext: Y.Text,
  targetOffset: number,
): string | null {
  let cursor = 0;
  for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
    if (typeof op.insert === "string") {
      cursor += op.insert.length;
    } else {
      if (
        cursor === targetOffset &&
        op.insert &&
        typeof op.insert === "object" &&
        "objId" in op.insert &&
        typeof op.insert.objId === "string"
      ) {
        return op.insert.objId;
      }
      cursor += 1;
    }
  }
  return null;
}

/**
 * WCAG AA (>= 4.5:1 against white label text) darkened accent shades derived
 * strictly from `@virgultum/content/word-doc/palettes` (zero raw color literals).
 */
export const WORD_DOC_PEER_PALETTE_HEXES: readonly string[] =
  DEFAULT_WORD_THEME_COLORS.filter(
    (entry) => entry.slot.startsWith("accent") && entry.slot !== "accent6",
  ).map((entry) => rgbToHex(applyWordColorTintShade(entry.rgb, -0.35)));

export interface WordDocStoryEditorProps {
  readonly session: WordDocSession;
  readonly storyId: string;
  /** Optional ordered subset of block IDs in `storyId` (used per section). */
  readonly blockIds?: readonly string[];
  readonly readonly: boolean;
  readonly active?: boolean;
  readonly showFormattingMarks?: boolean;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly showComments?: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly ariaLabel?: string;
  readonly testId?: string;
  readonly onActivateStory?: (storyId: string) => void;
  readonly onNavigateNote?: (noteStoryId: string) => void;
  readonly onContextMenu?: (event: ReactMouseEvent<HTMLDivElement>) => void;
}

interface RemoteCaretOverlayItem {
  readonly clientId: number;
  readonly name: string;
  readonly color: string;
  readonly caret: {
    readonly xPt: number;
    readonly yPt: number;
    readonly hPt: number;
  } | null;
  readonly rects: ReadonlyArray<{
    readonly xPt: number;
    readonly yPt: number;
    readonly wPt: number;
    readonly hPt: number;
  }>;
}

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;

function isOwnStoryTarget(
  target: EventTarget | null,
  rootEl: HTMLElement | null,
): boolean {
  if (!rootEl || !(target instanceof Node)) return false;
  const el = target instanceof HTMLElement ? target : target.parentElement;
  return el?.closest("[data-word-story-root]") === rootEl;
}

function sameTextSelection(
  a: WordDocSelection | null,
  b: WordDocTextSelection,
): boolean {
  if (!a || a.kind !== "text") return false;
  return (
    a.storyId === b.storyId &&
    a.anchor.blockId === b.anchor.blockId &&
    a.anchor.offset === b.anchor.offset &&
    a.focus.blockId === b.focus.blockId &&
    a.focus.offset === b.focus.offset
  );
}

function borderToCss(border: WordDocBorder | null | undefined): string {
  if (!isBorderDrawn(border)) return "none";
  const widthPt = Math.max(0.5, border.width);
  const style =
    border.style === "double"
      ? "double"
      : border.style === "dotted"
        ? "dotted"
        : border.style === "dashed" || border.style === "dotDash"
          ? "dashed"
          : "solid";
  const color = border.color ? rgbToHex(border.color) : "currentColor";
  return `${widthPt}pt ${style} ${color}`;
}

function underlineStyleToCss(style: WordUnderlineStyle): {
  readonly line: boolean;
  readonly decorationStyle?: CSSProperties["textDecorationStyle"];
  readonly thickness?: string;
} {
  switch (style) {
    case "none":
      return { line: false };
    case "double":
      return { line: true, decorationStyle: "double" };
    case "dotted":
      return { line: true, decorationStyle: "dotted" };
    case "dash":
    case "dotDash":
    case "dotDotDash":
      return { line: true, decorationStyle: "dashed" };
    case "wave":
    case "doubleWave":
      return { line: true, decorationStyle: "wavy" };
    case "thick":
      return { line: true, decorationStyle: "solid", thickness: "0.14em" };
    case "single":
    case "words":
    default:
      return { line: true, decorationStyle: "solid" };
  }
}

function buildRunStyle(resolved: WordDocResolvedChar): CssVarsStyle {
  const style: CssVarsStyle = {
    fontFamily: formatCssFontFamily(resolved.font, ["sans-serif"]),
    fontSize: `${resolved.size}pt`,
    fontWeight: resolved.bold ? 700 : 400,
    fontStyle: resolved.italic ? "italic" : "normal",
  };

  const textColor = resolveWordTextColorCss(resolved.color);
  if (textColor) {
    style["--word-run-color"] = textColor;
  }
  if (resolved.highlight) {
    style["--word-run-highlight"] = rgbToHex(resolved.highlight);
  }
  if (resolved.shading) {
    style["--word-run-shading"] = rgbToHex(resolved.shading);
  }

  const lines: string[] = [];
  const ul = underlineStyleToCss(resolved.underline);
  if (ul.line) {
    lines.push("underline");
    if (ul.decorationStyle) {
      style.textDecorationStyle = ul.decorationStyle;
    }
    if (ul.thickness) {
      style.textDecorationThickness = ul.thickness;
    }
    if (resolved.underlineColor) {
      style["--word-run-underline-color"] = rgbToHex(resolved.underlineColor);
    }
  }
  if (resolved.strike || resolved.doubleStrike) {
    lines.push("line-through");
  }
  if (lines.length > 0) {
    style.textDecorationLine = lines.join(" ");
  }

  if (resolved.vertAlign === "superscript") {
    style.verticalAlign = "super";
    style.fontSize = `${Math.max(6, resolved.size * 0.72)}pt`;
  } else if (resolved.vertAlign === "subscript") {
    style.verticalAlign = "sub";
    style.fontSize = `${Math.max(6, resolved.size * 0.72)}pt`;
  }

  if (resolved.caps) {
    style.textTransform = "uppercase";
  } else if (resolved.smallCaps) {
    style.fontVariantCaps = "small-caps";
  }

  if (resolved.spacing !== 0) {
    style.letterSpacing = `${resolved.spacing}pt`;
  }

  return style;
}

function readInlineObject(
  session: WordDocSession,
  objId: string,
): WordDocInlineObject | null {
  const objects = getWordDocObjects(session.ydoc);
  const raw = objects?.get(objId);
  const plain = toPlainObject(raw);
  if (!plain || typeof plain.type !== "string") return null;
  return plain as WordDocInlineObject;
}

function toRoman(num: number): string {
  if (num <= 0 || num >= 4000) return String(num);
  const table: ReadonlyArray<readonly [number, string]> = [
    [1000, "M"],
    [900, "CM"],
    [500, "D"],
    [400, "CD"],
    [100, "C"],
    [90, "XC"],
    [50, "L"],
    [40, "XL"],
    [10, "X"],
    [9, "IX"],
    [5, "V"],
    [4, "IV"],
    [1, "I"],
  ];
  let rem = num;
  let out = "";
  for (const [val, sym] of table) {
    while (rem >= val) {
      out += sym;
      rem -= val;
    }
  }
  return out;
}

function formatListMarker(
  session: WordDocSession,
  numId: number,
  level: number,
  counters: Map<string, number>,
): string {
  const meta = getWordDocMeta(session.ydoc);
  const numbering = toPlainObject(meta?.get("numbering"));
  const nums = Array.isArray(numbering?.nums)
    ? (numbering.nums as Array<Record<string, unknown>>)
    : [];
  // Matches `yjs_seed.rs` & `story-ops.ts` (`meta.numbering.abstracts`).
  const abstracts = Array.isArray(numbering?.abstracts)
    ? (numbering.abstracts as Array<Record<string, unknown>>)
    : [];

  const numEntry = nums.find((entry) => Number(entry.id) === numId);
  const abstractId = numEntry ? Number(numEntry.abstractId) : numId;
  const abstractEntry = abstracts.find(
    (entry) => Number(entry.id) === abstractId,
  );
  const levels = Array.isArray(abstractEntry?.levels)
    ? (abstractEntry.levels as Array<Record<string, unknown>>)
    : [];
  const levelDef = levels[level] ?? levels[0];
  const format =
    typeof levelDef?.format === "string" ? levelDef.format : "bullet";
  const start =
    typeof levelDef?.start === "number" && Number.isFinite(levelDef.start)
      ? Math.max(1, Math.floor(levelDef.start))
      : 1;

  if (format === "bullet") {
    const bulletGlyphs = ["\u2022", "\u25E6", "\u25AA"];
    return bulletGlyphs[level % bulletGlyphs.length]!;
  }

  // Reset deeper counters within the same list when a shallower level advances.
  for (let deeper = level + 1; deeper <= 8; deeper += 1) {
    counters.delete(`${numId}:${deeper}`);
  }

  const counterKey = `${numId}:${level}`;
  const nextVal = (counters.get(counterKey) ?? start - 1) + 1;
  counters.set(counterKey, nextVal);

  switch (format) {
    case "lowerLetter": {
      const idx = (nextVal - 1) % 26;
      return `${String.fromCharCode(97 + idx)}.`;
    }
    case "upperLetter": {
      const idx = (nextVal - 1) % 26;
      return `${String.fromCharCode(65 + idx)}.`;
    }
    case "lowerRoman":
      return `${toRoman(nextVal).toLowerCase()}.`;
    case "upperRoman":
      return `${toRoman(nextVal)}.`;
    default:
      return `${nextVal}.`;
  }
}

function getDeltaLength(op: WordDocTextDeltaOp): number {
  return typeof op.insert === "string" ? op.insert.length : 1;
}

/**
 * Project a `Y.Text` into a UTF-16 string whose length equals `ytext.length`
 * by representing every atomic inline embed as `\uFFFC` (UTF-16 length 1).
 */
function yTextToAlignedString(ytext: Y.Text): string {
  let out = "";
  for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
    out += typeof op.insert === "string" ? op.insert : EMBED_SENTINEL;
  }
  return out;
}

function stepBackUtf16(aligned: string, offset: number): number {
  if (offset <= 0) return 0;
  if (offset >= 2) {
    const low = aligned.charCodeAt(offset - 1);
    const high = aligned.charCodeAt(offset - 2);
    if (low >= 0xdc00 && low <= 0xdfff && high >= 0xd800 && high <= 0xdbff) {
      return 2;
    }
  }
  return 1;
}

function stepForwardUtf16(aligned: string, offset: number): number {
  if (offset >= aligned.length) return 0;
  if (offset + 1 < aligned.length) {
    const high = aligned.charCodeAt(offset);
    const low = aligned.charCodeAt(offset + 1);
    if (high >= 0xd800 && high <= 0xdbff && low >= 0xdc00 && low <= 0xdfff) {
      return 2;
    }
  }
  return 1;
}

function findWordBoundaryBackward(aligned: string, offset: number): number {
  if (offset <= 0) return 0;
  if (aligned[offset - 1] === EMBED_SENTINEL) {
    return offset - 1;
  }
  let i = offset;
  while (
    i > 0 &&
    aligned[i - 1] !== EMBED_SENTINEL &&
    /\s/.test(aligned[i - 1]!)
  ) {
    i -= 1;
  }
  while (
    i > 0 &&
    aligned[i - 1] !== EMBED_SENTINEL &&
    !/\s/.test(aligned[i - 1]!)
  ) {
    i -= 1;
  }
  return i;
}

function findWordBoundaryForward(aligned: string, offset: number): number {
  if (offset >= aligned.length) return aligned.length;
  if (aligned[offset] === EMBED_SENTINEL) {
    return offset + 1;
  }
  let i = offset;
  while (
    i < aligned.length &&
    aligned[i] !== EMBED_SENTINEL &&
    /\s/.test(aligned[i]!)
  ) {
    i += 1;
  }
  while (
    i < aligned.length &&
    aligned[i] !== EMBED_SENTINEL &&
    !/\s/.test(aligned[i]!)
  ) {
    i += 1;
  }
  return i;
}

function readTypingAttributesAt(
  session: WordDocSession,
  storyId: string,
  blockId: string,
  offset: number,
): WordDocCharProps | undefined {
  return getResolvedTypingAttrsAt(session, storyId, blockId, offset);
}

function listOwnParagraphElements(rootEl: HTMLElement): HTMLElement[] {
  const all = rootEl.querySelectorAll<HTMLElement>(
    '[data-word-block-kind="para"][data-word-block-id]',
  );
  const own: HTMLElement[] = [];
  for (const el of all) {
    if (el.closest("[data-word-story-root]") === rootEl) {
      own.push(el);
    }
  }
  return own;
}

function domPointToWordPoint(
  rootEl: HTMLElement,
  node: Node | null,
  domOffset: number,
): { readonly blockId: string; readonly offset: number } | null {
  if (!node || !rootEl.contains(node)) return null;

  const startEl =
    node.nodeType === Node.ELEMENT_NODE
      ? (node as HTMLElement)
      : node.parentElement;
  if (!startEl) return null;

  const nearestStory = startEl.closest("[data-word-story-root]");
  if (nearestStory !== rootEl) return null;

  const paraEl = startEl.closest<HTMLElement>(
    '[data-word-block-kind="para"][data-word-block-id]',
  );

  // Handle ancestor containers (`Ctrl+A` selecting root/epoch wrapper) vs.
  // intermediate non-paragraph elements (tables, hard page-break dividers).
  if (!paraEl) {
    const ownParas = listOwnParagraphElements(rootEl);
    if (ownParas.length === 0) return null;
    const isBlockListContainer =
      node === rootEl || node.parentElement === rootEl;
    if (node.nodeType === Node.ELEMENT_NODE && isBlockListContainer) {
      const container = node as HTMLElement;
      if (domOffset <= 0) {
        return { blockId: ownParas[0]!.dataset.wordBlockId!, offset: 0 };
      }
      if (domOffset >= container.childNodes.length) {
        const last = ownParas[ownParas.length - 1]!;
        return {
          blockId: last.dataset.wordBlockId!,
          offset: Number(last.dataset.wordParaLen ?? "0"),
        };
      }
      const refChild = container.childNodes[domOffset];
      if (refChild) {
        for (const para of ownParas) {
          const cmp = refChild.compareDocumentPosition(para);
          if (
            para === refChild ||
            (cmp & Node.DOCUMENT_POSITION_CONTAINED_BY) !== 0 ||
            (cmp & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
          ) {
            return { blockId: para.dataset.wordBlockId!, offset: 0 };
          }
        }
      }
      const last = ownParas[ownParas.length - 1]!;
      return {
        blockId: last.dataset.wordBlockId!,
        offset: Number(last.dataset.wordParaLen ?? "0"),
      };
    }
    // Intermediate non-paragraph node (table stub, hard page-break divider):
    // snap to the immediately adjacent paragraph rather than section start/end.
    for (const para of ownParas) {
      if (
        (node.compareDocumentPosition(para) &
          Node.DOCUMENT_POSITION_FOLLOWING) !==
        0
      ) {
        return { blockId: para.dataset.wordBlockId!, offset: 0 };
      }
    }
    const last = ownParas[ownParas.length - 1]!;
    return {
      blockId: last.dataset.wordBlockId!,
      offset: Number(last.dataset.wordParaLen ?? "0"),
    };
  }

  const blockId = paraEl.dataset.wordBlockId;
  if (!blockId) return null;
  const paraTotalLen = Number(paraEl.dataset.wordParaLen ?? "0");

  // Guard non-text paragraph adornments (list markers & formatting pilcrow).
  if (startEl.closest(".word-doc-list-marker")) {
    return { blockId, offset: 0 };
  }
  if (startEl.closest(".word-doc-pilcrow")) {
    return { blockId, offset: paraTotalLen };
  }
  if (startEl.matches("[data-word-placeholder]")) {
    return { blockId, offset: 0 };
  }

  const runEl = startEl.closest<HTMLElement>("[data-word-offset]");
  if (runEl && paraEl.contains(runEl)) {
    const runStart = Number(runEl.dataset.wordOffset ?? "0");
    const runLen = Number(runEl.dataset.wordLen ?? "0");
    if (runEl.dataset.wordEmbed === "true") {
      return {
        blockId,
        offset: domOffset > 0 ? runStart + 1 : runStart,
      };
    }
    if (node.nodeType === Node.TEXT_NODE) {
      const clamped = Math.max(0, Math.min(runLen, domOffset));
      return { blockId, offset: runStart + clamped };
    }
    let local = 0;
    for (let i = 0; i < Math.min(domOffset, runEl.childNodes.length); i += 1) {
      local += runEl.childNodes[i]?.textContent?.length ?? 0;
    }
    return { blockId, offset: runStart + Math.min(runLen, local) };
  }

  if (node === paraEl) {
    const children = paraEl.childNodes;
    if (domOffset <= 0) {
      return { blockId, offset: 0 };
    }
    let lastEnd = 0;
    for (let i = 0; i < Math.min(domOffset, children.length); i += 1) {
      const child = children[i];
      if (
        child instanceof HTMLElement &&
        child.dataset.wordOffset !== undefined
      ) {
        const start = Number(child.dataset.wordOffset);
        const len = Number(child.dataset.wordLen ?? "0");
        lastEnd = Math.max(lastEnd, start + len);
      }
    }
    return { blockId, offset: lastEnd };
  }

  return { blockId, offset: Math.min(paraTotalLen, Math.max(0, domOffset)) };
}

function wordPointToDomPoint(
  rootEl: HTMLElement,
  blockId: string,
  utf16Offset: number,
): { readonly node: Node; readonly offset: number } | null {
  const escapedId =
    typeof CSS !== "undefined" && typeof CSS.escape === "function"
      ? CSS.escape(blockId)
      : blockId.replaceAll('"', '\\"');
  const candidates = rootEl.querySelectorAll<HTMLElement>(
    `[data-word-block-kind="para"][data-word-block-id="${escapedId}"]`,
  );
  let paraEl: HTMLElement | null = null;
  for (const el of candidates) {
    if (el.closest("[data-word-story-root]") === rootEl) {
      paraEl = el;
      break;
    }
  }
  if (!paraEl) return null;

  const runs = paraEl.querySelectorAll<HTMLElement>("[data-word-offset]");
  if (runs.length === 0) {
    const placeholder = paraEl.querySelector("[data-word-placeholder]");
    if (placeholder) {
      const idx = Array.prototype.indexOf.call(paraEl.childNodes, placeholder);
      return { node: paraEl, offset: Math.max(0, idx) };
    }
    return { node: paraEl, offset: 0 };
  }

  let lastRun: HTMLElement | null = null;
  for (const run of runs) {
    if (run.closest("[data-word-story-root]") !== rootEl) continue;
    const start = Number(run.dataset.wordOffset ?? "0");
    const len = Number(run.dataset.wordLen ?? "0");
    const end = start + len;
    lastRun = run;

    if (utf16Offset < start) {
      const idx = Array.prototype.indexOf.call(paraEl.childNodes, run);
      return { node: paraEl, offset: Math.max(0, idx) };
    }

    if (run.dataset.wordEmbed === "true") {
      if (utf16Offset <= start) {
        const idx = Array.prototype.indexOf.call(paraEl.childNodes, run);
        return { node: paraEl, offset: Math.max(0, idx) };
      }
      if (utf16Offset === end) {
        const idx = Array.prototype.indexOf.call(paraEl.childNodes, run);
        return { node: paraEl, offset: Math.max(0, idx + 1) };
      }
      continue;
    }

    if (utf16Offset >= start && utf16Offset <= end) {
      const walker = document.createTreeWalker(run, NodeFilter.SHOW_TEXT);
      let remaining = utf16Offset - start;
      let textNode = walker.nextNode() as Text | null;
      let lastText: Text | null = null;
      while (textNode) {
        lastText = textNode;
        if (remaining <= textNode.length) {
          return { node: textNode, offset: remaining };
        }
        remaining -= textNode.length;
        textNode = walker.nextNode() as Text | null;
      }
      if (lastText) {
        return { node: lastText, offset: lastText.length };
      }
      return { node: run, offset: 0 };
    }
  }

  if (lastRun) {
    if (lastRun.dataset.wordEmbed === "true") {
      const idx = Array.prototype.indexOf.call(paraEl.childNodes, lastRun);
      return { node: paraEl, offset: Math.max(0, idx + 1) };
    }
    const walker = document.createTreeWalker(lastRun, NodeFilter.SHOW_TEXT);
    let lastText: Text | null = null;
    let cur = walker.nextNode() as Text | null;
    while (cur) {
      lastText = cur;
      cur = walker.nextNode() as Text | null;
    }
    if (lastText) {
      return { node: lastText, offset: lastText.length };
    }
  }

  return { node: paraEl, offset: paraEl.childNodes.length };
}

function peerColorFor(peer: WordDocRemotePeerSelection): string {
  if (
    typeof peer.color === "string" &&
    peer.color.trim().length > 0 &&
    !peer.color.includes("grey") &&
    !peer.color.includes("gray")
  ) {
    return peer.color;
  }
  return WORD_DOC_PEER_PALETTE_HEXES[
    Math.abs(peer.clientId) % WORD_DOC_PEER_PALETTE_HEXES.length
  ]!;
}

function extractClipboardFiles(dt: DataTransfer): File[] {
  const seen = new Set<string>();
  const out: File[] = [];
  const push = (file: File | null) => {
    if (!file) return;
    const sig = `${file.name}:${file.size}:${file.type}:${file.lastModified}`;
    if (seen.has(sig)) return;
    seen.add(sig);
    out.push(file);
  };
  for (const file of Array.from(dt.files)) {
    push(file);
  }
  for (const item of Array.from(dt.items ?? [])) {
    if (item.kind === "file") {
      push(item.getAsFile());
    }
  }
  return out;
}

function resolveDropPoint(
  rootEl: HTMLElement,
  clientX: number,
  clientY: number,
): { readonly blockId: string; readonly offset: number } | null {
  const docAny = document as Document & {
    caretPositionFromPoint?: (
      x: number,
      y: number,
    ) => { offsetNode: Node; offset: number } | null;
    caretRangeFromPoint?: (x: number, y: number) => Range | null;
  };
  if (typeof docAny.caretPositionFromPoint === "function") {
    const pos = docAny.caretPositionFromPoint(clientX, clientY);
    if (pos) {
      return domPointToWordPoint(rootEl, pos.offsetNode, pos.offset);
    }
  }
  if (typeof docAny.caretRangeFromPoint === "function") {
    const range = docAny.caretRangeFromPoint(clientX, clientY);
    if (range) {
      return domPointToWordPoint(
        rootEl,
        range.startContainer,
        range.startOffset,
      );
    }
  }
  return null;
}

/**
 * Core collaborative WordCraft Story Editor bound directly to one Yjs story
 * (`body`, `header:*`, `footer:*`, `footnote:*`, `endnote:*`, `cell:*`, `textbox:*`).
 *
 * Uses native `contentEditable` with `beforeinput` interception, IME composition
 * guards, BCP-47 `lang` spellcheck, BiDi/RTL directionality, strict URL/font/
 * paste/drop sanitization, nested-story event isolation, Wave 3 node-renderer &
 * CSS Custom Highlight hooks, and live remote peer cursor projection.
 */
export function WordDocStoryEditor({
  session,
  storyId,
  blockIds,
  readonly,
  active = true,
  showFormattingMarks = false,
  markupMode = "no_markup",
  showComments = false,
  workspaceId,
  docId,
  ariaLabel,
  testId,
  onActivateStory,
  onNavigateNote,
  onContextMenu,
}: WordDocStoryEditorProps) {
  const t = useI18n();
  const rootRef = useRef<HTMLDivElement>(null);
  const isComposingRef = useRef(false);
  const pendingRenderWhileComposingRef = useRef(false);
  const compositionSelectionRef = useRef<WordDocTextSelection | null>(null);
  const lastCompositionEndRef = useRef<{
    readonly text: string;
    readonly timestamp: number;
  } | null>(null);
  const lastRestoredSelectionRef = useRef<WordDocTextSelection | null>(null);
  const lastObservedSessionSelectionRef = useRef<WordDocSelection | null>(null);

  const [docVersion, setDocVersion] = useState(0);
  const [domEpoch, setDomEpoch] = useState(0);
  const [remoteOverlays, setRemoteOverlays] = useState<
    readonly RemoteCaretOverlayItem[]
  >([]);

  useEffect(() => {
    return session.subscribe(() => {
      // Defer React DOM reconciliation while OS IME composition is open so
      // remote edits/awareness never abort an active composition window.
      if (isComposingRef.current) {
        pendingRenderWhileComposingRef.current = true;
        return;
      }
      setDocVersion((v) => v + 1);
    });
  }, [session]);

  const { allBlocks, visibleBlocks, visibleBlockIdSet, styleSheet } =
    useMemo(() => {
      void docVersion;
      const ordered = listOrderedStoryBlocks(session.ydoc, storyId);
      const sheet: WordDocStyleSheet = getWordDocStyleSheet(session.ydoc);
      if (!blockIds) {
        return {
          allBlocks: ordered,
          visibleBlocks: ordered,
          visibleBlockIdSet: new Set(ordered.map((b) => b.blockId)),
          styleSheet: sheet,
        };
      }
      const allowed = new Set(blockIds);
      const visible = ordered.filter((block) => allowed.has(block.blockId));
      return {
        allBlocks: ordered,
        visibleBlocks: visible,
        visibleBlockIdSet: new Set(visible.map((b) => b.blockId)),
        styleSheet: sheet,
      };
    }, [blockIds, docVersion, session.ydoc, storyId]);

  const readSelectionFromDom = useCallback((): WordDocTextSelection | null => {
    const rootEl = rootRef.current;
    if (!rootEl) return null;
    const domSel = window.getSelection();
    if (!domSel || domSel.rangeCount === 0) return null;
    const anchor = domPointToWordPoint(
      rootEl,
      domSel.anchorNode,
      domSel.anchorOffset,
    );
    const focus = domPointToWordPoint(
      rootEl,
      domSel.focusNode,
      domSel.focusOffset,
    );
    if (!anchor || !focus) return null;
    return {
      kind: "text",
      storyId,
      anchor,
      focus,
    };
  }, [storyId]);

  const resolveStoredTextSelection = useCallback(
    (stored: WordDocTextSelection): WordDocTextSelection | null => {
      const anchorYText = getParagraphYText(
        session.ydoc,
        storyId,
        stored.anchor.blockId,
      );
      const focusYText = getParagraphYText(
        session.ydoc,
        storyId,
        stored.focus.blockId,
      );
      if (!anchorYText || !focusYText) return null;

      const anchorOffset = clampUtf16Offset(
        anchorYText,
        stored.anchor.relPos
          ? (resolveParagraphRelPos(
              session.ydoc,
              storyId,
              stored.anchor.blockId,
              stored.anchor.relPos,
            ) ?? stored.anchor.offset)
          : stored.anchor.offset,
      );
      const focusOffset = clampUtf16Offset(
        focusYText,
        stored.focus.relPos
          ? (resolveParagraphRelPos(
              session.ydoc,
              storyId,
              stored.focus.blockId,
              stored.focus.relPos,
            ) ?? stored.focus.offset)
          : stored.focus.offset,
      );
      return {
        kind: "text",
        storyId,
        anchor: { blockId: stored.anchor.blockId, offset: anchorOffset },
        focus: { blockId: stored.focus.blockId, offset: focusOffset },
      };
    },
    [session.ydoc, storyId],
  );

  const resolveCurrentTextSelection =
    useCallback((): WordDocTextSelection | null => {
      const fromDom = readSelectionFromDom();
      if (fromDom) {
        const verified = resolveStoredTextSelection(fromDom);
        if (verified) return verified;
      }
      const stored = session.selection;
      if (stored?.kind === "text" && stored.storyId === storyId) {
        const verified = resolveStoredTextSelection(stored);
        if (verified) return verified;
      }
      // Graceful fallback if the active paragraph was concurrently deleted by a remote peer.
      const fallbackPara =
        visibleBlocks.find((b): b is WordDocParaBlock => b.kind === "para") ??
        allBlocks.find((b): b is WordDocParaBlock => b.kind === "para");
      if (!fallbackPara) return null;
      return {
        kind: "text",
        storyId,
        anchor: {
          blockId: fallbackPara.blockId,
          offset: fallbackPara.text.length,
        },
        focus: {
          blockId: fallbackPara.blockId,
          offset: fallbackPara.text.length,
        },
      };
    }, [
      allBlocks,
      readSelectionFromDom,
      resolveStoredTextSelection,
      session.selection,
      storyId,
      visibleBlocks,
    ]);

  const deleteSelectionInTransaction = useCallback(
    (
      sel: WordDocTextSelection,
    ): { readonly blockId: string; readonly offset: number } =>
      deleteTextSelectionInSession(session, storyId, sel),
    [session, storyId],
  );

  const insertPlainText = useCallback(
    (text: string, overrideSel?: WordDocTextSelection | null) => {
      if (readonly || session.readonly) return;
      const sel = overrideSel ?? resolveCurrentTextSelection();
      if (!sel) return;
      if (!getParagraphYText(session.ydoc, storyId, sel.anchor.blockId)) return;

      const editCheck = checkControlRangeEditability(
        session.ydoc,
        storyId,
        sel.anchor.blockId,
        sel.anchor.offset,
        sel.focus.blockId,
        sel.focus.offset,
        "insert",
      );
      if (!editCheck.allowed) return;

      let nextBlockId = sel.anchor.blockId;
      let nextOffset = sel.anchor.offset;

      session.transactLocal(() => {
        let point = isCollapsedWordSelection(sel)
          ? { blockId: sel.anchor.blockId, offset: sel.anchor.offset }
          : deleteSelectionInTransaction(sel);
        const cleared = prepareEditableControlForDirectTyping(
          session.ydoc,
          storyId,
          point.blockId,
          point.offset,
          session.localOrigin,
        );
        if (cleared) {
          point = cleared;
        }
        const typingAttrs = readTypingAttributesAt(
          session,
          storyId,
          point.blockId,
          point.offset,
        );
        nextBlockId = point.blockId;
        nextOffset = session.insertText(
          storyId,
          point.blockId,
          point.offset,
          text,
          typingAttrs,
        );
      });

      session.setSelection({
        kind: "text",
        storyId,
        anchor: { blockId: nextBlockId, offset: nextOffset },
        focus: { blockId: nextBlockId, offset: nextOffset },
      });
    },
    [
      deleteSelectionInTransaction,
      readonly,
      resolveCurrentTextSelection,
      session,
      storyId,
    ],
  );

  const toggleQuickMark = useCallback(
    (mark: "bold" | "italic" | "underline") => {
      if (readonly || session.readonly) return;
      const sel = resolveCurrentTextSelection();
      if (sel) {
        session.setSelection(sel);
      }
      toggleWordQuickMark(session, storyId, mark);
    },
    [readonly, resolveCurrentTextSelection, session, storyId],
  );

  // Sync browser DOM selection changes into `WordDocSession` without echoing
  // programmatically restored selections after remote peer edits.
  useEffect(() => {
    const handleSelectionChange = () => {
      if (isComposingRef.current) return;
      const curSel = session.selection;
      if (
        (curSel?.kind === "tableCells" || curSel?.kind === "object") &&
        !(
          document.activeElement instanceof Node &&
          rootRef.current?.contains(document.activeElement)
        )
      ) {
        return;
      }
      const next = readSelectionFromDom();
      if (!next) return;
      if (
        lastRestoredSelectionRef.current &&
        sameTextSelection(lastRestoredSelectionRef.current, next)
      ) {
        lastRestoredSelectionRef.current = null;
        return;
      }
      lastRestoredSelectionRef.current = null;
      if (!sameTextSelection(session.selection, next)) {
        session.setSelection(next);
      }
    };
    document.addEventListener("selectionchange", handleSelectionChange);
    return () => {
      document.removeEventListener("selectionchange", handleSelectionChange);
    };
  }, [readSelectionFromDom, session]);

  // Native `beforeinput` interception with strict nested-story event isolation.
  useEffect(() => {
    const rootEl = rootRef.current;
    if (!rootEl) return;

    const handleBeforeInput = (event: InputEvent) => {
      if (!isOwnStoryTarget(event.target, rootEl)) return;

      if (readonly || session.readonly || !active) {
        event.preventDefault();
        return;
      }

      if (
        isComposingRef.current &&
        (event.inputType === "insertCompositionText" ||
          event.inputType === "deleteCompositionText")
      ) {
        return;
      }

      // Suppress duplicate synthetic `beforeinput` fired by some browsers right
      // after `compositionend` already committed the composed text.
      if (
        lastCompositionEndRef.current &&
        (event.inputType === "insertText" ||
          event.inputType === "insertCompositionText") &&
        performance.now() - lastCompositionEndRef.current.timestamp <
          COMPOSITION_DEDUP_WINDOW_MS &&
        event.data === lastCompositionEndRef.current.text
      ) {
        event.preventDefault();
        lastCompositionEndRef.current = null;
        return;
      }

      const sel = resolveCurrentTextSelection();
      if (!sel) {
        event.preventDefault();
        return;
      }

      switch (event.inputType) {
        case "insertText": {
          event.preventDefault();
          const data = event.data ?? "";
          if (data.length > 0) {
            insertPlainText(data, sel);
          }
          return;
        }
        case "insertReplacementText": {
          event.preventDefault();
          const data =
            event.data ?? event.dataTransfer?.getData("text/plain") ?? "";
          if (!data) return;
          let targetSel: WordDocTextSelection = sel;
          const targetRange = event.getTargetRanges?.()[0];
          if (targetRange) {
            const startPt = domPointToWordPoint(
              rootEl,
              targetRange.startContainer,
              targetRange.startOffset,
            );
            const endPt = domPointToWordPoint(
              rootEl,
              targetRange.endContainer,
              targetRange.endOffset,
            );
            if (startPt && endPt) {
              targetSel = {
                kind: "text",
                storyId,
                anchor: startPt,
                focus: endPt,
              };
            }
          }
          insertPlainText(data, targetSel);
          return;
        }
        case "insertParagraph": {
          event.preventDefault();
          if (!getParagraphYText(session.ydoc, storyId, sel.anchor.blockId)) {
            return;
          }
          const paraCheck = checkControlRangeEditability(
            session.ydoc,
            storyId,
            sel.anchor.blockId,
            sel.anchor.offset,
            sel.focus.blockId,
            sel.focus.offset,
            "insertParagraph",
          );
          if (!paraCheck.allowed) return;
          let targetBlockId = sel.anchor.blockId;
          let targetOffset = 0;
          session.transactLocal(() => {
            let point = isCollapsedWordSelection(sel)
              ? { blockId: sel.anchor.blockId, offset: sel.anchor.offset }
              : deleteSelectionInTransaction(sel);
            const cleared = prepareEditableControlForDirectTyping(
              session.ydoc,
              storyId,
              point.blockId,
              point.offset,
              session.localOrigin,
            );
            if (cleared) {
              point = cleared;
            }
            const split = session.splitParagraph(
              storyId,
              point.blockId,
              point.offset,
            );
            targetBlockId = split.rightBlockId;
            targetOffset = 0;
          });
          session.setSelection({
            kind: "text",
            storyId,
            anchor: { blockId: targetBlockId, offset: targetOffset },
            focus: { blockId: targetBlockId, offset: targetOffset },
          });
          return;
        }
        case "insertLineBreak": {
          event.preventDefault();
          const brCheck = checkControlRangeEditability(
            session.ydoc,
            storyId,
            sel.anchor.blockId,
            sel.anchor.offset,
            sel.focus.blockId,
            sel.focus.offset,
            "insertParagraph",
          );
          if (!brCheck.allowed) return;
          insertPlainText("\n", sel);
          return;
        }
        case "deleteContentBackward":
        case "deleteWordBackward":
        case "deleteSoftLineBackward":
        case "deleteHardLineBackward": {
          event.preventDefault();
          if (!isCollapsedWordSelection(sel)) {
            const delCheck = checkControlRangeEditability(
              session.ydoc,
              storyId,
              sel.anchor.blockId,
              sel.anchor.offset,
              sel.focus.blockId,
              sel.focus.offset,
              "delete",
            );
            if (!delCheck.allowed) return;
            let point = {
              blockId: sel.anchor.blockId,
              offset: sel.anchor.offset,
            };
            session.transactLocal(() => {
              point = deleteSelectionInTransaction(sel);
            });
            session.setSelection({
              kind: "text",
              storyId,
              anchor: point,
              focus: point,
            });
            return;
          }

          const ytext = getParagraphYText(
            session.ydoc,
            storyId,
            sel.anchor.blockId,
          );
          if (!ytext) return;
          const offset = clampUtf16Offset(ytext, sel.anchor.offset);
          if (offset > 0) {
            const aligned = yTextToAlignedString(ytext);
            const nextOffset =
              event.inputType === "deleteWordBackward"
                ? findWordBoundaryBackward(aligned, offset)
                : event.inputType === "deleteSoftLineBackward" ||
                    event.inputType === "deleteHardLineBackward"
                  ? 0
                  : offset - stepBackUtf16(aligned, offset);
            const delLen = Math.max(1, offset - nextOffset);
            const backCheck = checkControlRangeEditability(
              session.ydoc,
              storyId,
              sel.anchor.blockId,
              offset - delLen,
              sel.anchor.blockId,
              offset,
              "delete",
            );
            if (!backCheck.allowed) return;
            if (delLen === 1 && aligned[offset - 1] === EMBED_SENTINEL) {
              const targetRange = listContentControls(
                session.ydoc,
                storyId,
              ).find(
                (r) =>
                  (r.startBlockId === sel.anchor.blockId &&
                    r.startOffset === offset - 1) ||
                  (r.endBlockId === sel.anchor.blockId &&
                    r.endOffset === offset - 1),
              );
              if (targetRange) {
                const res = deleteContentControl(
                  session.ydoc,
                  storyId,
                  targetRange.startObjId,
                  { keepContent: true, origin: session.localOrigin },
                );
                if (!res.ok) return;
                const removedBefore =
                  targetRange.startBlockId === sel.anchor.blockId &&
                  targetRange.startOffset < offset
                    ? targetRange.endBlockId === sel.anchor.blockId &&
                      targetRange.endOffset < offset
                      ? 2
                      : 1
                    : 1;
                const nextPos = Math.max(0, offset - removedBefore);
                session.setSelection({
                  kind: "text",
                  storyId,
                  anchor: { blockId: sel.anchor.blockId, offset: nextPos },
                  focus: { blockId: sel.anchor.blockId, offset: nextPos },
                });
                return;
              }
              const embedObjId = findInlineEmbedObjIdAt(ytext, offset - 1);
              const embedPlain = embedObjId
                ? toPlainObject(
                    getWordDocObjects(session.ydoc)?.get(embedObjId),
                  )
                : null;
              if (embedObjId && embedPlain?.type === "shape") {
                deleteWordShape(
                  session.ydoc,
                  storyId,
                  sel.anchor.blockId,
                  embedObjId,
                  session.localOrigin,
                );
              } else {
                session.deleteInlineEmbed(
                  storyId,
                  sel.anchor.blockId,
                  offset - 1,
                );
              }
            } else {
              session.deleteRange(
                storyId,
                sel.anchor.blockId,
                offset - delLen,
                delLen,
              );
            }
            session.setSelection({
              kind: "text",
              storyId,
              anchor: { blockId: sel.anchor.blockId, offset: offset - delLen },
              focus: { blockId: sel.anchor.blockId, offset: offset - delLen },
            });
            return;
          }

          const blocks = listOrderedStoryBlocks(session.ydoc, storyId);
          const idx = blocks.findIndex((b) => b.blockId === sel.anchor.blockId);
          const prevBlock = idx > 0 ? blocks[idx - 1] : undefined;
          if (prevBlock?.kind === "para") {
            const mergeCheck = checkControlRangeEditability(
              session.ydoc,
              storyId,
              prevBlock.blockId,
              prevBlock.text.length,
              sel.anchor.blockId,
              0,
              "delete",
            );
            if (!mergeCheck.allowed) return;
            const merged = session.mergeWithNextParagraph(
              storyId,
              prevBlock.blockId,
            );
            if (merged) {
              session.setSelection({
                kind: "text",
                storyId,
                anchor: {
                  blockId: merged.mergedBlockId,
                  offset: merged.joinOffset,
                },
                focus: {
                  blockId: merged.mergedBlockId,
                  offset: merged.joinOffset,
                },
              });
            }
          }
          return;
        }
        case "deleteContentForward":
        case "deleteWordForward": {
          event.preventDefault();
          if (!isCollapsedWordSelection(sel)) {
            const delCheck = checkControlRangeEditability(
              session.ydoc,
              storyId,
              sel.anchor.blockId,
              sel.anchor.offset,
              sel.focus.blockId,
              sel.focus.offset,
              "delete",
            );
            if (!delCheck.allowed) return;
            let point = {
              blockId: sel.anchor.blockId,
              offset: sel.anchor.offset,
            };
            session.transactLocal(() => {
              point = deleteSelectionInTransaction(sel);
            });
            session.setSelection({
              kind: "text",
              storyId,
              anchor: point,
              focus: point,
            });
            return;
          }

          const ytext = getParagraphYText(
            session.ydoc,
            storyId,
            sel.anchor.blockId,
          );
          if (!ytext) return;
          const offset = clampUtf16Offset(ytext, sel.anchor.offset);
          if (offset < ytext.length) {
            const aligned = yTextToAlignedString(ytext);
            const targetEnd =
              event.inputType === "deleteWordForward"
                ? findWordBoundaryForward(aligned, offset)
                : offset + stepForwardUtf16(aligned, offset);
            const delLen = Math.max(1, targetEnd - offset);
            const fwdCheck = checkControlRangeEditability(
              session.ydoc,
              storyId,
              sel.anchor.blockId,
              offset,
              sel.anchor.blockId,
              offset + delLen,
              "delete",
            );
            if (!fwdCheck.allowed) return;
            if (delLen === 1 && aligned[offset] === EMBED_SENTINEL) {
              const targetRange = listContentControls(
                session.ydoc,
                storyId,
              ).find(
                (r) =>
                  (r.startBlockId === sel.anchor.blockId &&
                    r.startOffset === offset) ||
                  (r.endBlockId === sel.anchor.blockId &&
                    r.endOffset === offset),
              );
              if (targetRange) {
                const res = deleteContentControl(
                  session.ydoc,
                  storyId,
                  targetRange.startObjId,
                  { keepContent: true, origin: session.localOrigin },
                );
                if (!res.ok) return;
                const removedBefore =
                  targetRange.startBlockId === sel.anchor.blockId &&
                  targetRange.startOffset < offset
                    ? 1
                    : 0;
                const nextPos = Math.max(0, offset - removedBefore);
                session.setSelection({
                  kind: "text",
                  storyId,
                  anchor: { blockId: sel.anchor.blockId, offset: nextPos },
                  focus: { blockId: sel.anchor.blockId, offset: nextPos },
                });
                return;
              }
              const embedObjId = findInlineEmbedObjIdAt(ytext, offset);
              const embedPlain = embedObjId
                ? toPlainObject(
                    getWordDocObjects(session.ydoc)?.get(embedObjId),
                  )
                : null;
              if (embedObjId && embedPlain?.type === "shape") {
                deleteWordShape(
                  session.ydoc,
                  storyId,
                  sel.anchor.blockId,
                  embedObjId,
                  session.localOrigin,
                );
              } else {
                session.deleteInlineEmbed(storyId, sel.anchor.blockId, offset);
              }
            } else {
              session.deleteRange(storyId, sel.anchor.blockId, offset, delLen);
            }
            session.setSelection({
              kind: "text",
              storyId,
              anchor: { blockId: sel.anchor.blockId, offset },
              focus: { blockId: sel.anchor.blockId, offset },
            });
            return;
          }

          const blocks = listOrderedStoryBlocks(session.ydoc, storyId);
          const idx = blocks.findIndex((b) => b.blockId === sel.anchor.blockId);
          if (
            idx >= 0 &&
            idx + 1 < blocks.length &&
            blocks[idx + 1]?.kind === "para"
          ) {
            const mergeCheck = checkControlRangeEditability(
              session.ydoc,
              storyId,
              sel.anchor.blockId,
              offset,
              blocks[idx + 1]!.blockId,
              0,
              "delete",
            );
            if (!mergeCheck.allowed) return;
            session.mergeWithNextParagraph(storyId, sel.anchor.blockId);
            session.setSelection({
              kind: "text",
              storyId,
              anchor: { blockId: sel.anchor.blockId, offset },
              focus: { blockId: sel.anchor.blockId, offset },
            });
          }
          return;
        }
        case "deleteByCut": {
          event.preventDefault();
          if (!isCollapsedWordSelection(sel)) {
            const cutCheck = checkControlRangeEditability(
              session.ydoc,
              storyId,
              sel.anchor.blockId,
              sel.anchor.offset,
              sel.focus.blockId,
              sel.focus.offset,
              "delete",
            );
            if (!cutCheck.allowed) return;
            let point = {
              blockId: sel.anchor.blockId,
              offset: sel.anchor.offset,
            };
            session.transactLocal(() => {
              point = deleteSelectionInTransaction(sel);
            });
            session.setSelection({
              kind: "text",
              storyId,
              anchor: point,
              focus: point,
            });
          }
          return;
        }
        case "deleteByDrag":
          // Block implicit deletion so internal drag-and-drop never discards text.
          event.preventDefault();
          return;
        case "historyUndo":
          event.preventDefault();
          session.undo();
          return;
        case "historyRedo":
          event.preventDefault();
          session.redo();
          return;
        case "formatBold":
          event.preventDefault();
          toggleQuickMark("bold");
          return;
        case "formatItalic":
          event.preventDefault();
          toggleQuickMark("italic");
          return;
        case "formatUnderline":
          event.preventDefault();
          toggleQuickMark("underline");
          return;
        case "insertFromPaste":
        case "insertFromPasteAsQuotation":
        case "insertFromDrop":
        default:
          event.preventDefault();
          return;
      }
    };

    rootEl.addEventListener("beforeinput", handleBeforeInput);
    return () => {
      rootEl.removeEventListener("beforeinput", handleBeforeInput);
    };
  }, [
    active,
    deleteSelectionInTransaction,
    insertPlainText,
    readonly,
    resolveCurrentTextSelection,
    session,
    storyId,
    toggleQuickMark,
  ]);

  // Restore browser DOM Selection from Y.RelativePosition after every Yjs/React
  // update, with canvas-scoped cross-section focus handoff triggered ONLY on a
  // local selection transition of this session (never stealing focus from a
  // sibling Split View pane or hijacking scroll on remote edits).
  useLayoutEffect(() => {
    const sel = session.selection;
    const prevSel = lastObservedSessionSelectionRef.current;
    lastObservedSessionSelectionRef.current = sel;
    const selectionMovedLocally = prevSel !== sel;

    if (isComposingRef.current || !active) return;
    const rootEl = rootRef.current;
    if (!rootEl) return;

    if (!sel || sel.kind !== "text" || sel.storyId !== storyId) return;
    if (!visibleBlockIdSet.has(sel.focus.blockId)) return;

    const activeEl = document.activeElement;
    const focusInsideSelf = Boolean(activeEl && rootEl.contains(activeEl));
    if (!focusInsideSelf) {
      if (!selectionMovedLocally || readonly) {
        return;
      }
      const myCanvas = rootEl.closest('[data-testid="word-doc-canvas-scroll"]');
      const sameCanvasStory = Boolean(
        myCanvas &&
        activeEl instanceof HTMLElement &&
        activeEl.closest("[data-word-story-root]") &&
        activeEl.closest('[data-testid="word-doc-canvas-scroll"]') === myCanvas,
      );
      const droppedAfterLocalMove =
        prevSel !== null && (activeEl === document.body || activeEl === null);
      if (!sameCanvasStory && !droppedAfterLocalMove) {
        return;
      }
      rootEl.focus({ preventScroll: false });
    }

    const resolvedSel = resolveStoredTextSelection(sel);
    if (!resolvedSel) return;

    const anchorDom = wordPointToDomPoint(
      rootEl,
      resolvedSel.anchor.blockId,
      resolvedSel.anchor.offset,
    );
    const focusDom = wordPointToDomPoint(
      rootEl,
      resolvedSel.focus.blockId,
      resolvedSel.focus.offset,
    );
    if (!anchorDom || !focusDom) return;

    const domSel = window.getSelection();
    if (!domSel) return;
    if (
      domSel.anchorNode === anchorDom.node &&
      domSel.anchorOffset === anchorDom.offset &&
      domSel.focusNode === focusDom.node &&
      domSel.focusOffset === focusDom.offset
    ) {
      return;
    }

    try {
      lastRestoredSelectionRef.current = resolvedSel;
      domSel.setBaseAndExtent(
        anchorDom.node,
        anchorDom.offset,
        focusDom.node,
        focusDom.offset,
      );
    } catch {
      lastRestoredSelectionRef.current = null;
    }
  }, [
    active,
    docVersion,
    domEpoch,
    readonly,
    resolveStoredTextSelection,
    session.selection,
    storyId,
    visibleBlockIdSet,
  ]);

  const resolveTextRange = useCallback(
    (blockId: string, startOffset: number, endOffset: number): Range | null => {
      const rootEl = rootRef.current;
      if (!rootEl) return null;
      const startDom = wordPointToDomPoint(rootEl, blockId, startOffset);
      const endDom = wordPointToDomPoint(rootEl, blockId, endOffset);
      if (!startDom || !endDom) return null;
      try {
        const range = document.createRange();
        range.setStart(startDom.node, startDom.offset);
        range.setEnd(endDom.node, endDom.offset);
        return range;
      } catch {
        return null;
      }
    },
    [],
  );

  // Pre-wired Wave 3 CSS Custom Highlight story decorations.
  useEffect(() => {
    const rootEl = rootRef.current;
    if (!rootEl) return;
    const baseCtx = {
      storyId,
      rootElement: rootEl,
      session,
      resolveTextRange,
    };
    const cleanupFind = applyFindReplaceStoryDecorations(baseCtx);
    const cleanupComments = applyCommentStoryDecorations({
      ...baseCtx,
      showComments,
    });
    const cleanupRevisions = applyRevisionStoryDecorations({
      ...baseCtx,
      markupMode,
    });
    return () => {
      cleanupFind();
      cleanupComments();
      cleanupRevisions();
    };
  }, [
    docVersion,
    domEpoch,
    markupMode,
    resolveTextRange,
    session,
    showComments,
    storyId,
  ]);

  // Project live remote peer cursors & cross-section selection highlights.
  const recomputeRemoteOverlays = useCallback(() => {
    const rootEl = rootRef.current;
    if (!rootEl || visibleBlocks.length === 0) {
      setRemoteOverlays((prev) => (prev.length === 0 ? prev : []));
      return;
    }
    const peers = session
      .getRemoteSelections()
      .filter(
        (peer) =>
          peer.selection.kind === "text" && peer.selection.storyId === storyId,
      );
    if (peers.length === 0) {
      setRemoteOverlays((prev) => (prev.length === 0 ? prev : []));
      return;
    }

    const rootRect = rootEl.getBoundingClientRect();
    const visibleParas = visibleBlocks.filter(
      (b): b is WordDocParaBlock => b.kind === "para",
    );
    if (visibleParas.length === 0) {
      setRemoteOverlays((prev) => (prev.length === 0 ? prev : []));
      return;
    }

    const blockIndexMap = new Map<string, number>();
    allBlocks.forEach((b, idx) => blockIndexMap.set(b.blockId, idx));
    const firstVisibleIdx = blockIndexMap.get(visibleParas[0]!.blockId) ?? 0;
    const lastVisibleIdx =
      blockIndexMap.get(visibleParas[visibleParas.length - 1]!.blockId) ??
      allBlocks.length - 1;

    const items: RemoteCaretOverlayItem[] = [];

    for (const peer of peers) {
      const sel = peer.selection as WordDocTextSelection;

      // 1. Caret position (only when `focus` falls inside this section's story view).
      let caretPos: RemoteCaretOverlayItem["caret"] = null;
      const focusDom = visibleBlockIdSet.has(sel.focus.blockId)
        ? wordPointToDomPoint(rootEl, sel.focus.blockId, sel.focus.offset)
        : null;
      if (focusDom) {
        let caretRect: DOMRect | null = null;
        try {
          const caretRange = document.createRange();
          caretRange.setStart(focusDom.node, focusDom.offset);
          caretRange.collapse(true);
          const rects = caretRange.getClientRects();
          caretRect = rects[0] ?? null;
          if (!caretRect || (caretRect.height === 0 && caretRect.width === 0)) {
            const bound = caretRange.getBoundingClientRect();
            if (bound.height > 0) {
              caretRect = bound;
            }
          }
        } catch {
          caretRect = null;
        }
        if (!caretRect) {
          // For empty paragraphs (incl. RTL/centered/indented), measure the
          // `<br data-word-placeholder>` box rather than the full paragraph edge.
          const containerEl =
            focusDom.node instanceof HTMLElement
              ? focusDom.node
              : focusDom.node.parentElement;
          const placeholder = containerEl?.querySelector<HTMLElement>(
            "[data-word-placeholder]",
          );
          caretRect =
            placeholder?.getBoundingClientRect() ??
            containerEl?.getBoundingClientRect() ??
            null;
        }
        if (caretRect) {
          caretPos = {
            xPt: (caretRect.left - rootRect.left) * PX_TO_PT,
            yPt: (caretRect.top - rootRect.top) * PX_TO_PT,
            hPt: Math.max(11, caretRect.height * PX_TO_PT),
          };
        }
      }

      // 2. Selection highlight rects (clamped to this section when spanning sections).
      const highlightRects: Array<{
        readonly xPt: number;
        readonly yPt: number;
        readonly wPt: number;
        readonly hPt: number;
      }> = [];

      if (!isCollapsedWordSelection(sel)) {
        const { start, end } = normalizeTextSelectionOrder(session.ydoc, sel);
        const startIdx = blockIndexMap.get(start.blockId) ?? -1;
        const endIdx = blockIndexMap.get(end.blockId) ?? -1;
        if (
          startIdx !== -1 &&
          endIdx !== -1 &&
          endIdx >= firstVisibleIdx &&
          startIdx <= lastVisibleIdx
        ) {
          const clampedStartBlock =
            startIdx < firstVisibleIdx
              ? visibleParas[0]!.blockId
              : start.blockId;
          const clampedStartOffset =
            startIdx < firstVisibleIdx ? 0 : start.offset;
          const clampedEndBlock =
            endIdx > lastVisibleIdx
              ? visibleParas[visibleParas.length - 1]!.blockId
              : end.blockId;
          const clampedEndOffset =
            endIdx > lastVisibleIdx
              ? visibleParas[visibleParas.length - 1]!.text.length
              : end.offset;

          const startDom = wordPointToDomPoint(
            rootEl,
            clampedStartBlock,
            clampedStartOffset,
          );
          const endDom = wordPointToDomPoint(
            rootEl,
            clampedEndBlock,
            clampedEndOffset,
          );
          if (startDom && endDom) {
            try {
              const selRange = document.createRange();
              selRange.setStart(startDom.node, startDom.offset);
              selRange.setEnd(endDom.node, endDom.offset);
              for (const rect of Array.from(selRange.getClientRects())) {
                if (rect.width <= 0 || rect.height <= 0) continue;
                highlightRects.push({
                  xPt: (rect.left - rootRect.left) * PX_TO_PT,
                  yPt: (rect.top - rootRect.top) * PX_TO_PT,
                  wPt: rect.width * PX_TO_PT,
                  hPt: rect.height * PX_TO_PT,
                });
              }
            } catch {
              // Ignore transient range errors.
            }
          }
        }
      }

      if (caretPos || highlightRects.length > 0) {
        items.push({
          clientId: peer.clientId,
          name: peer.user?.name || t["Collaborator"](),
          color: peerColorFor(peer),
          caret: caretPos,
          rects: highlightRects,
        });
      }
    }

    setRemoteOverlays(items);
  }, [allBlocks, session, storyId, t, visibleBlockIdSet, visibleBlocks]);

  useLayoutEffect(() => {
    recomputeRemoteOverlays();
  }, [docVersion, domEpoch, recomputeRemoteOverlays]);

  useEffect(() => {
    const rootEl = rootRef.current;
    if (!rootEl || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      recomputeRemoteOverlays();
    });
    observer.observe(rootEl);
    return () => observer.disconnect();
  }, [recomputeRemoteOverlays]);

  const handleCompositionStart = useCallback(
    (event: React.CompositionEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      if (readonly || session.readonly || !active) return;
      event.stopPropagation();
      isComposingRef.current = true;
      const sel = resolveCurrentTextSelection();
      compositionSelectionRef.current = sel
        ? (attachRelPosToSelection(session.ydoc, sel) as WordDocTextSelection)
        : null;
    },
    [active, readonly, resolveCurrentTextSelection, session],
  );

  const handleCompositionEnd = useCallback(
    (event: React.CompositionEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      event.stopPropagation();
      isComposingRef.current = false;
      const composed = event.data ?? "";
      const storedCompSel = compositionSelectionRef.current;
      compositionSelectionRef.current = null;
      const resolvedCompSel = storedCompSel
        ? (resolveStoredTextSelection(storedCompSel) ??
          resolveCurrentTextSelection())
        : resolveCurrentTextSelection();

      setDomEpoch((e) => e + 1);
      if (composed.length > 0 && !readonly && !session.readonly && active) {
        lastCompositionEndRef.current = {
          text: composed,
          timestamp: performance.now(),
        };
        insertPlainText(composed, resolvedCompSel);
      }
      if (pendingRenderWhileComposingRef.current) {
        pendingRenderWhileComposingRef.current = false;
        setDocVersion((v) => v + 1);
      }
    },
    [
      active,
      insertPlainText,
      readonly,
      resolveCurrentTextSelection,
      resolveStoredTextSelection,
      session.readonly,
    ],
  );

  const handleKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      event.stopPropagation();

      const mod = event.metaKey || event.ctrlKey;
      const lower = event.key.toLowerCase();

      if (mod && !event.altKey && !event.shiftKey && lower === "a") {
        const firstPara = visibleBlocks.find(
          (b): b is WordDocParaBlock => b.kind === "para",
        );
        const lastPara = [...visibleBlocks]
          .reverse()
          .find((b): b is WordDocParaBlock => b.kind === "para");
        if (firstPara && lastPara) {
          event.preventDefault();
          const allSel: WordDocTextSelection = {
            kind: "text",
            storyId,
            anchor: { blockId: firstPara.blockId, offset: 0 },
            focus: {
              blockId: lastPara.blockId,
              offset: lastPara.text.length,
            },
          };
          session.commitSelection(allSel);
          const rootEl = rootRef.current;
          if (rootEl) {
            const startDom = wordPointToDomPoint(rootEl, firstPara.blockId, 0);
            const endDom = wordPointToDomPoint(
              rootEl,
              lastPara.blockId,
              lastPara.text.length,
            );
            const domSel = window.getSelection();
            if (startDom && endDom && domSel) {
              try {
                lastRestoredSelectionRef.current = allSel;
                domSel.setBaseAndExtent(
                  startDom.node,
                  startDom.offset,
                  endDom.node,
                  endDom.offset,
                );
              } catch {
                lastRestoredSelectionRef.current = null;
              }
            }
          }
        }
        return;
      }

      if (readonly || !active || session.readonly) return;

      if (event.shiftKey && !mod && !event.altKey && event.key === "F9") {
        const objects = getWordDocObjects(session.ydoc);
        const curSel = session.selection;
        let toggled = false;
        if (curSel && curSel.kind === "object" && curSel.storyId === storyId) {
          const obj = toPlainObject(objects?.get(curSel.objId));
          if (obj?.type === "field" || obj?.type === "fieldStart") {
            event.preventDefault();
            toggleFieldCodeView(
              session.ydoc,
              curSel.objId,
              undefined,
              session.localOrigin,
            );
            toggled = true;
          }
        }
        if (!toggled) {
          const textSel = resolveCurrentTextSelection();
          if (textSel) {
            const ordered = normalizeTextSelectionOrder(session.ydoc, textSel);
            const storyBlocks = listOrderedStoryBlocks(session.ydoc, storyId);
            const startIdx = storyBlocks.findIndex(
              (b) => b.blockId === ordered.start.blockId,
            );
            const endIdx = storyBlocks.findIndex(
              (b) => b.blockId === ordered.end.blockId,
            );
            const fieldIds: string[] = [];
            if (startIdx !== -1 && endIdx !== -1 && endIdx >= startIdx) {
              const collapsed =
                ordered.start.blockId === ordered.end.blockId &&
                ordered.start.offset === ordered.end.offset;
              for (let i = startIdx; i <= endIdx; i += 1) {
                const blk = storyBlocks[i];
                if (blk.kind !== "para") continue;
                const delta = getParagraphDelta(
                  session.ydoc,
                  storyId,
                  blk.blockId,
                );
                let pos = 0;
                for (const op of delta) {
                  if (typeof op.insert === "string") {
                    pos += op.insert.length;
                    continue;
                  }
                  if (
                    op.insert &&
                    typeof op.insert === "object" &&
                    "objId" in op.insert &&
                    typeof op.insert.objId === "string"
                  ) {
                    const plain = toPlainObject(objects?.get(op.insert.objId));
                    if (
                      plain?.type === "field" ||
                      plain?.type === "fieldStart"
                    ) {
                      const inSelection = collapsed
                        ? pos === ordered.start.offset ||
                          pos === ordered.start.offset - 1
                        : (i > startIdx || pos >= ordered.start.offset) &&
                          (i < endIdx || pos < ordered.end.offset);
                      if (inSelection) {
                        fieldIds.push(op.insert.objId);
                      }
                    }
                  }
                  pos += 1;
                }
              }
              if (fieldIds.length === 0) {
                const { range } = listWordFields(session.ydoc, storyId);
                for (const rf of range) {
                  const rStartIdx = storyBlocks.findIndex(
                    (b) => b.blockId === rf.startBlockId,
                  );
                  const rEndIdx = storyBlocks.findIndex(
                    (b) => b.blockId === rf.endBlockId,
                  );
                  if (rStartIdx === -1 || rEndIdx === -1) continue;
                  const afterStart =
                    startIdx > rStartIdx ||
                    (startIdx === rStartIdx &&
                      ordered.start.offset >= rf.startOffset);
                  const beforeEnd =
                    endIdx < rEndIdx ||
                    (endIdx === rEndIdx && ordered.end.offset <= rf.endOffset);
                  if (afterStart && beforeEnd) {
                    fieldIds.push(rf.startObjId);
                  }
                }
              }
            }
            if (fieldIds.length > 0) {
              event.preventDefault();
              session.transactLocal(() => {
                for (const fid of fieldIds) {
                  toggleFieldCodeView(
                    session.ydoc,
                    fid,
                    undefined,
                    session.localOrigin,
                  );
                }
              });
            }
          }
        }
        return;
      }

      if (mod && !event.altKey && lower === "z") {
        event.preventDefault();
        if (event.shiftKey) {
          session.redo();
        } else {
          session.undo();
        }
        return;
      }

      if (event.ctrlKey && !event.metaKey && !event.altKey && lower === "y") {
        event.preventDefault();
        session.redo();
        return;
      }

      if (mod && !event.altKey && !event.shiftKey) {
        if (lower === "b") {
          event.preventDefault();
          toggleQuickMark("bold");
          return;
        }
        if (lower === "i") {
          event.preventDefault();
          toggleQuickMark("italic");
          return;
        }
        if (lower === "u") {
          event.preventDefault();
          toggleQuickMark("underline");
          return;
        }
      }

      if (event.key === "Tab") {
        event.preventDefault();
        if (!event.shiftKey) {
          insertPlainText("\t");
        }
      }
    },
    [
      active,
      insertPlainText,
      readonly,
      resolveCurrentTextSelection,
      session,
      storyId,
      toggleQuickMark,
      visibleBlocks,
    ],
  );

  const handlePointerUp = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      event.stopPropagation();
      const next = readSelectionFromDom();
      if (next) {
        session.commitSelection(next);
      }
    },
    [readSelectionFromDom, session],
  );

  const handleKeyUp = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      event.stopPropagation();
      if (
        event.shiftKey ||
        event.key.startsWith("Arrow") ||
        event.key === "Home" ||
        event.key === "End"
      ) {
        const next = readSelectionFromDom();
        if (next) {
          session.commitSelection(next);
        }
      }
    },
    [readSelectionFromDom, session],
  );

  const writeSelectionToClipboard = useCallback(
    (
      event: ReactClipboardEvent<HTMLDivElement>,
    ): WordDocTextSelection | null => {
      const sel = resolveCurrentTextSelection();
      if (!sel || isCollapsedWordSelection(sel)) return null;
      const payload = serializeSelectionForClipboard(session, storyId, sel);
      if (!payload) return null;
      event.preventDefault();
      event.clipboardData.setData("text/plain", payload.plain);
      event.clipboardData.setData("text/html", payload.html);
      return sel;
    },
    [resolveCurrentTextSelection, session, storyId],
  );

  const handleCopy = useCallback(
    (event: ReactClipboardEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      event.stopPropagation();
      writeSelectionToClipboard(event);
    },
    [writeSelectionToClipboard],
  );

  const handleCut = useCallback(
    (event: ReactClipboardEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      event.stopPropagation();
      const sel = writeSelectionToClipboard(event);
      if (!sel || readonly || session.readonly || !active) return;
      const cutCheck = checkControlRangeEditability(
        session.ydoc,
        storyId,
        sel.anchor.blockId,
        sel.anchor.offset,
        sel.focus.blockId,
        sel.focus.offset,
        "delete",
      );
      if (!cutCheck.allowed) return;
      let point = { blockId: sel.anchor.blockId, offset: sel.anchor.offset };
      session.transactLocal(() => {
        point = deleteSelectionInTransaction(sel);
      });
      session.setSelection({
        kind: "text",
        storyId,
        anchor: point,
        focus: point,
      });
    },
    [
      active,
      deleteSelectionInTransaction,
      readonly,
      session,
      storyId,
      writeSelectionToClipboard,
    ],
  );

  const runSanitizedPaste = useCallback(
    (input: {
      readonly html: string;
      readonly text: string;
      readonly files: readonly File[];
    }) => {
      void session
        .pasteClipboardData(input)
        .then((result) => {
          if (result.blockedUrls > 0 || result.blockedExternalImages > 0) {
            notify({
              title: t["com.myoxus.word-doc.canvas.paste-sanitized"](),
            });
          }
        })
        .catch(() => {
          notify.error({
            title: t["com.myoxus.common.operation-failed"](),
          });
        });
    },
    [session, t],
  );

  const handlePaste = useCallback(
    (event: ReactClipboardEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      event.preventDefault();
      event.stopPropagation();
      if (readonly || session.readonly || !active) return;
      const freshSel = readSelectionFromDom();
      if (freshSel) {
        session.setSelection(freshSel);
      }
      const html = event.clipboardData.getData("text/html");
      const text = event.clipboardData.getData("text/plain");
      const files = extractClipboardFiles(event.clipboardData);
      if (!html && !text && files.length === 0) return;

      const isMultiLinePayload =
        /[\r\n]/.test(text) || /<(?:p|div|br|li|h[1-6]|tr)\b/i.test(html);
      let targetSel = freshSel ?? resolveCurrentTextSelection();
      if (!targetSel) {
        const fallbackPara = listOrderedStoryBlocks(session.ydoc, storyId).find(
          (b): b is WordDocParaBlock => b.kind === "para",
        );
        if (!fallbackPara) return;
        const endOff = fallbackPara.text.length;
        targetSel = {
          kind: "text",
          storyId,
          anchor: { blockId: fallbackPara.blockId, offset: endOff },
          focus: { blockId: fallbackPara.blockId, offset: endOff },
        };
        session.setSelection(targetSel);
      }
      if (targetSel) {
        const pasteCheck = checkControlRangeEditability(
          session.ydoc,
          storyId,
          targetSel.anchor.blockId,
          targetSel.anchor.offset,
          targetSel.focus.blockId,
          targetSel.focus.offset,
          isMultiLinePayload ? "insertParagraph" : "insert",
        );
        if (!pasteCheck.allowed) return;
        let caretPt = {
          blockId: targetSel.anchor.blockId,
          offset: targetSel.anchor.offset,
        };
        let selectionUpdated = false;
        session.transactLocal(() => {
          if (!isCollapsedWordSelection(targetSel)) {
            caretPt = deleteSelectionInTransaction(targetSel);
            selectionUpdated = true;
          }
          const cleared = prepareEditableControlForDirectTyping(
            session.ydoc,
            storyId,
            caretPt.blockId,
            caretPt.offset,
            session.localOrigin,
          );
          if (cleared) {
            caretPt = cleared;
            selectionUpdated = true;
          }
        });
        if (selectionUpdated) {
          session.setSelection({
            kind: "text",
            storyId,
            anchor: caretPt,
            focus: caretPt,
          });
        }
      }
      runSanitizedPaste({ html, text, files });
    },
    [
      active,
      deleteSelectionInTransaction,
      readSelectionFromDom,
      readonly,
      resolveCurrentTextSelection,
      runSanitizedPaste,
      session,
      storyId,
    ],
  );

  const handleDragOver = useCallback(
    (event: ReactDragEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      event.preventDefault();
      event.stopPropagation();
      if (event.dataTransfer) {
        event.dataTransfer.dropEffect =
          readonly || session.readonly || !active ? "none" : "copy";
      }
    },
    [active, readonly, session.readonly],
  );

  const handleDrop = useCallback(
    (event: ReactDragEvent<HTMLDivElement>) => {
      if (!isOwnStoryTarget(event.target, rootRef.current)) return;
      event.preventDefault();
      event.stopPropagation();
      if (readonly || session.readonly || !active) return;
      const html = event.dataTransfer.getData("text/html");
      const text = event.dataTransfer.getData("text/plain");
      const files = extractClipboardFiles(event.dataTransfer);
      if (!html && !text && files.length === 0) return;

      const isMultiLineDrop =
        /[\r\n]/.test(text) || /<(?:p|div|br|li|h[1-6]|tr)\b/i.test(html);
      const rootEl = rootRef.current;
      let targetSel: WordDocTextSelection | null = null;
      if (rootEl) {
        const dropPt = resolveDropPoint(rootEl, event.clientX, event.clientY);
        if (dropPt) {
          targetSel = {
            kind: "text",
            storyId,
            anchor: dropPt,
            focus: dropPt,
          };
        }
      }
      if (!targetSel) {
        targetSel = resolveCurrentTextSelection();
      }
      if (!targetSel) {
        const fallbackPara = listOrderedStoryBlocks(session.ydoc, storyId).find(
          (b): b is WordDocParaBlock => b.kind === "para",
        );
        if (!fallbackPara) return;
        const endOff = fallbackPara.text.length;
        targetSel = {
          kind: "text",
          storyId,
          anchor: { blockId: fallbackPara.blockId, offset: endOff },
          focus: { blockId: fallbackPara.blockId, offset: endOff },
        };
      }

      const dropCheck = checkControlRangeEditability(
        session.ydoc,
        storyId,
        targetSel.anchor.blockId,
        targetSel.anchor.offset,
        targetSel.focus.blockId,
        targetSel.focus.offset,
        isMultiLineDrop ? "insertParagraph" : "insert",
      );
      if (!dropCheck.allowed) return;

      let caretPt = {
        blockId: targetSel.anchor.blockId,
        offset: targetSel.anchor.offset,
      };
      session.transactLocal(() => {
        if (!isCollapsedWordSelection(targetSel)) {
          caretPt = deleteSelectionInTransaction(targetSel);
        }
        const cleared = prepareEditableControlForDirectTyping(
          session.ydoc,
          storyId,
          caretPt.blockId,
          caretPt.offset,
          session.localOrigin,
        );
        if (cleared) {
          caretPt = cleared;
        }
      });
      session.setSelection({
        kind: "text",
        storyId,
        anchor: caretPt,
        focus: caretPt,
      });
      runSanitizedPaste({ html, text, files });
    },
    [
      active,
      deleteSelectionInTransaction,
      readonly,
      resolveCurrentTextSelection,
      runSanitizedPaste,
      session,
      storyId,
    ],
  );

  const selectedObjId =
    session.selection?.kind === "object" &&
    session.selection.storyId === storyId
      ? session.selection.objId
      : null;

  const handleSelectObject = useCallback(
    (blockId: string, offset: number, objId: string) => {
      session.commitSelection({
        kind: "object",
        storyId,
        blockId,
        objId,
        offset,
      });
    },
    [session, storyId],
  );

  const renderNestedStory = useCallback(
    (
      nestedStoryId: string,
      options?: { readonly compact?: boolean; readonly readonly?: boolean },
    ): ReactNode => (
      <WordDocStoryEditor
        session={session}
        storyId={nestedStoryId}
        readonly={readonly || Boolean(options?.readonly)}
        active={active}
        showFormattingMarks={showFormattingMarks}
        markupMode={markupMode}
        showComments={showComments}
        workspaceId={workspaceId}
        docId={docId}
        testId={
          options?.compact
            ? `word-doc-nested-story-${nestedStoryId}`
            : undefined
        }
        onActivateStory={onActivateStory}
        onNavigateNote={onNavigateNote}
        onContextMenu={onContextMenu}
      />
    ),
    [
      active,
      docId,
      markupMode,
      onActivateStory,
      onContextMenu,
      onNavigateNote,
      readonly,
      session,
      showComments,
      showFormattingMarks,
      workspaceId,
    ],
  );

  const listMarkers = useMemo(() => {
    const counters = new Map<string, number>();
    const map = new Map<string, string>();
    for (const blk of allBlocks) {
      if (blk.kind !== "para") continue;
      const resolved = resolveEffectiveParaProps(
        styleSheet,
        blk.props,
      ).resolved;
      if (resolved.numbering) {
        map.set(
          blk.blockId,
          formatListMarker(
            session,
            resolved.numbering.num,
            resolved.numbering.level,
            counters,
          ),
        );
      }
    }
    return map;
  }, [allBlocks, session, styleSheet]);

  const storyControlRanges = useMemo<readonly WordDocControlRange[]>(() => {
    void docVersion;
    return listContentControls(session.ydoc, storyId);
  }, [docVersion, session.ydoc, storyId]);

  const blockIndexById = useMemo(() => {
    const map = new Map<string, number>();
    allBlocks.forEach((b, idx) => map.set(b.blockId, idx));
    return map;
  }, [allBlocks]);

  return (
    <div
      ref={rootRef}
      className="word-doc-story-root"
      contentEditable={!readonly && active}
      suppressContentEditableWarning
      role="textbox"
      aria-multiline="true"
      aria-readonly={readonly || !active}
      aria-label={ariaLabel}
      data-word-story-root={storyId}
      data-word-story-active={active ? "true" : "false"}
      data-testid={testId ?? `word-doc-story-${storyId}`}
      onMouseDown={(event) => {
        if (!isOwnStoryTarget(event.target, rootRef.current)) return;
        event.stopPropagation();
        onActivateStory?.(storyId);
      }}
      onFocus={(event) => {
        if (!isOwnStoryTarget(event.target, rootRef.current)) return;
        event.stopPropagation();
        onActivateStory?.(storyId);
      }}
      onPointerUp={handlePointerUp}
      onKeyDown={handleKeyDown}
      onKeyUp={handleKeyUp}
      onCompositionStart={handleCompositionStart}
      onCompositionEnd={handleCompositionEnd}
      onCopy={handleCopy}
      onCut={handleCut}
      onPaste={handlePaste}
      onDragOver={handleDragOver}
      onDrop={handleDrop}
      onContextMenu={(event) => {
        if (!isOwnStoryTarget(event.target, rootRef.current)) return;
        event.stopPropagation();
        onContextMenu?.(event);
      }}
    >
      <div key={domEpoch}>
        {visibleBlocks.map((block: WordDocBlock, blockIndex: number) => {
          if (block.kind === "table") {
            return (
              <WordDocTableView
                key={block.blockId}
                session={session}
                storyId={storyId}
                block={block}
                readonly={readonly}
                showFormattingMarks={showFormattingMarks}
                onActivateStory={onActivateStory}
                renderStory={renderNestedStory}
              />
            );
          }

          const resolvedPara = resolveEffectiveParaProps(
            styleSheet,
            block.props,
          ).resolved;
          const delta = getParagraphDelta(session.ydoc, storyId, block.blockId);
          const paraLen = block.text.length;
          const listMarker = listMarkers.get(block.blockId);

          const startPadPt = Math.max(0, resolvedPara.indentLeft);
          const endPadPt = Math.max(0, resolvedPara.indentRight);
          const physicalPadLeftPt = resolvedPara.bidi ? endPadPt : startPadPt;
          const physicalPadRightPt = resolvedPara.bidi ? startPadPt : endPadPt;

          // `craft_wordmodel::Align` is logical (`left` = start, `right` = end),
          // so mapping to CSS `start`/`end` matches `Align::visual(bidi)` on both
          // LTR (`dir="ltr"`) and RTL (`dir="rtl"`) paragraphs unconditionally.
          const textAlignValue: CSSProperties["textAlign"] =
            resolvedPara.align === "distribute"
              ? "justify"
              : resolvedPara.align === "left"
                ? "start"
                : resolvedPara.align === "right"
                  ? "end"
                  : resolvedPara.align;

          const paraStyle: CssVarsStyle = {
            textAlign: textAlignValue,
            paddingInlineStart:
              startPadPt !== 0 ? `${startPadPt}pt` : undefined,
            paddingInlineEnd: endPadPt !== 0 ? `${endPadPt}pt` : undefined,
            "--word-para-pad-left": `${physicalPadLeftPt}pt`,
            "--word-para-pad-right": `${physicalPadRightPt}pt`,
            textIndent:
              resolvedPara.indentFirst !== 0
                ? `${resolvedPara.indentFirst}pt`
                : undefined,
            marginTop:
              resolvedPara.spaceBefore > 0
                ? `${resolvedPara.spaceBefore}pt`
                : undefined,
            marginBottom:
              resolvedPara.spaceAfter > 0
                ? `${resolvedPara.spaceAfter}pt`
                : undefined,
            lineHeight:
              resolvedPara.lineSpacing.rule === "multiple"
                ? String(Math.max(0.8, resolvedPara.lineSpacing.value))
                : `${Math.max(8, resolvedPara.lineSpacing.value)}pt`,
          };

          if (resolvedPara.shading) {
            paraStyle["--word-para-shading"] = rgbToHex(resolvedPara.shading);
          }
          const hasBorders = Boolean(resolvedPara.borders);
          if (resolvedPara.borders) {
            paraStyle["--word-para-border-top"] = borderToCss(
              resolvedPara.borders.top,
            );
            paraStyle["--word-para-border-right"] = borderToCss(
              resolvedPara.borders.right,
            );
            paraStyle["--word-para-border-bottom"] = borderToCss(
              resolvedPara.borders.bottom,
            );
            paraStyle["--word-para-border-left"] = borderToCss(
              resolvedPara.borders.left,
            );
          }

          const paraDefaultChar = resolveEffectiveCharProps(
            styleSheet,
            block.props?.style,
            block.mark,
          ).resolved;
          const paraLang = paraDefaultChar.lang
            ? sanitizeWordBcp47Lang(paraDefaultChar.lang)
            : null;

          let runOffset = 0;
          const runNodes: ReactNode[] = [];
          const seenObjKeyCount = new Map<string, number>();
          for (let opIndex = 0; opIndex < delta.length; opIndex += 1) {
            const op = delta[opIndex]!;
            const opStart = runOffset;
            const opLen = getDeltaLength(op);
            runOffset += opLen;

            if (typeof op.insert === "string") {
              const resolvedChar = resolveEffectiveCharProps(
                styleSheet,
                block.props?.style,
                op.attributes,
              ).resolved;
              const runStyle = buildRunStyle(resolvedChar);
              const safeLang = resolvedChar.lang
                ? sanitizeWordBcp47Lang(resolvedChar.lang)
                : null;
              const rawLink = op.attributes?.link;
              const safeHref =
                typeof rawLink === "string" && rawLink.trim().length > 0
                  ? trySanitizeWordUrl(rawLink)
                  : null;
              const blockedLink =
                typeof rawLink === "string" &&
                rawLink.trim().length > 0 &&
                !safeHref;

              const curBlockIdx = blockIndexById.get(block.blockId) ?? -1;
              let innermostControl: WordDocControlRange | null = null;
              let anyEnclosingLocked = false;
              if (curBlockIdx >= 0 && storyControlRanges.length > 0) {
                for (const cr of storyControlRanges) {
                  const rsIdx = blockIndexById.get(cr.startBlockId) ?? -1;
                  const reIdx = blockIndexById.get(cr.endBlockId) ?? -1;
                  if (rsIdx < 0 || reIdx < 0) continue;
                  const afterStart =
                    curBlockIdx > rsIdx ||
                    (curBlockIdx === rsIdx && opStart > cr.startOffset);
                  const beforeEnd =
                    curBlockIdx < reIdx ||
                    (curBlockIdx === reIdx && opStart + opLen <= cr.endOffset);
                  if (afterStart && beforeEnd) {
                    // `listContentControls` emits inner controls before outer ones.
                    if (!innermostControl) {
                      innermostControl = cr;
                    }
                    if (!canEditControlContent(cr.control.lock)) {
                      anyEnclosingLocked = true;
                    }
                  }
                }
              }

              const commonProps = {
                key: `${opStart}:${opIndex}`,
                "data-word-offset": opStart,
                "data-word-len": opLen,
                "data-word-control-range": innermostControl
                  ? "true"
                  : undefined,
                "data-word-control-placeholder": innermostControl?.control
                  .showingPlaceholder
                  ? "true"
                  : undefined,
                "data-word-control-locked": anyEnclosingLocked
                  ? "true"
                  : undefined,
                dir: resolvedChar.rtl ? ("rtl" as const) : undefined,
                lang: safeLang ?? undefined,
                spellCheck: !resolvedChar.noProof,
                style: runStyle,
              };

              if (safeHref) {
                const isAnchor = safeHref.startsWith("#");
                runNodes.push(
                  <a
                    {...commonProps}
                    className="word-doc-run word-doc-run-link"
                    href={safeHref}
                    target={isAnchor ? undefined : "_blank"}
                    rel={isAnchor ? undefined : "noopener noreferrer"}
                    title={
                      typeof op.attributes?.linkTooltip === "string"
                        ? op.attributes.linkTooltip
                        : safeHref
                    }
                    onClick={(event) => {
                      if (isAnchor) {
                        event.preventDefault();
                        if (event.metaKey || event.ctrlKey || readonly) {
                          openSafeWordDrawingLink(
                            safeHref,
                            event.currentTarget,
                          );
                        }
                        return;
                      }
                      if (!event.metaKey && !event.ctrlKey && !readonly) {
                        event.preventDefault();
                      }
                    }}
                  >
                    {op.insert}
                  </a>,
                );
              } else {
                runNodes.push(
                  <span
                    {...commonProps}
                    className={
                      blockedLink
                        ? "word-doc-run word-doc-run-blocked-link"
                        : "word-doc-run"
                    }
                    data-word-blocked-link={blockedLink ? "true" : undefined}
                    title={
                      blockedLink
                        ? t["com.myoxus.word-doc.canvas.blocked-link-title"]()
                        : undefined
                    }
                  >
                    {op.insert}
                  </span>,
                );
              }
              continue;
            }

            if ("kind" in op.insert && op.insert.kind === "break") {
              if (op.insert.breakType === "column") {
                runNodes.push(
                  <span
                    key={`brk:${opStart}:${opIndex}`}
                    className="word-doc-column-break"
                    contentEditable={false}
                    data-word-offset={opStart}
                    data-word-len={1}
                    data-word-embed="true"
                  >
                    {showFormattingMarks
                      ? t["com.myoxus.word-doc.canvas.column-break"]()
                      : ""}
                  </span>,
                );
              } else {
                // Full-bleed visual hard page-break sheet split (works mid-paragraph & trailing).
                runNodes.push(
                  <span
                    key={`pbrk:${opStart}:${opIndex}`}
                    className="word-doc-hard-page-break"
                    contentEditable={false}
                    data-word-offset={opStart}
                    data-word-len={1}
                    data-word-embed="true"
                    data-word-page-break="inline"
                  >
                    {showFormattingMarks ? (
                      <span className="word-doc-page-break-badge">
                        {t["com.myoxus.word-doc.canvas.page-break"]()}
                      </span>
                    ) : null}
                  </span>,
                );
              }
              continue;
            }

            if ("objId" in op.insert && typeof op.insert.objId === "string") {
              const objId = op.insert.objId;
              const objData = readInlineObject(session, objId);
              if (!objData) continue;
              const dupIdx = seenObjKeyCount.get(objId) ?? 0;
              seenObjKeyCount.set(objId, dupIdx + 1);
              let embedEnclosingLocked = false;
              if (
                objData.type !== "controlStart" &&
                objData.type !== "controlEnd" &&
                storyControlRanges.length > 0
              ) {
                const curBlockIdx = blockIndexById.get(block.blockId) ?? -1;
                if (curBlockIdx >= 0) {
                  for (const cr of storyControlRanges) {
                    if (canEditControlContent(cr.control.lock)) continue;
                    const rsIdx = blockIndexById.get(cr.startBlockId) ?? -1;
                    const reIdx = blockIndexById.get(cr.endBlockId) ?? -1;
                    if (rsIdx < 0 || reIdx < 0) continue;
                    const afterStart =
                      curBlockIdx > rsIdx ||
                      (curBlockIdx === rsIdx && opStart > cr.startOffset);
                    const beforeEnd =
                      curBlockIdx < reIdx ||
                      (curBlockIdx === reIdx && opStart < cr.endOffset);
                    if (afterStart && beforeEnd) {
                      embedEnclosingLocked = true;
                      break;
                    }
                  }
                }
              }
              runNodes.push(
                <span
                  key={dupIdx === 0 ? `obj:${objId}` : `obj:${objId}:${dupIdx}`}
                  contentEditable={false}
                  data-word-offset={opStart}
                  data-word-len={1}
                  data-word-embed="true"
                >
                  {renderWordDocInlineObject({
                    session,
                    storyId,
                    blockId: block.blockId,
                    offset: opStart,
                    objId,
                    objectData: objData,
                    readonly: readonly || embedEnclosingLocked,
                    selected: selectedObjId === objId,
                    workspaceId,
                    docId,
                    onSelectObject: (id) =>
                      handleSelectObject(block.blockId, opStart, id),
                    onNavigateNote,
                    renderStory: renderNestedStory,
                  })}
                </span>,
              );
            }
          }

          return (
            <Fragment key={block.blockId}>
              {resolvedPara.pageBreakBefore && blockIndex > 0 ? (
                <div
                  className="word-doc-hard-page-break"
                  contentEditable={false}
                  data-word-page-break="before"
                >
                  {showFormattingMarks ? (
                    <span className="word-doc-page-break-badge">
                      {t["com.myoxus.word-doc.canvas.page-break"]()}
                    </span>
                  ) : null}
                </div>
              ) : null}
              <p
                className="word-doc-paragraph"
                dir={resolvedPara.bidi ? "rtl" : "ltr"}
                lang={paraLang ?? undefined}
                spellCheck={!paraDefaultChar.noProof}
                style={paraStyle}
                data-word-block-id={block.blockId}
                data-word-block-kind="para"
                data-word-para-len={paraLen}
                data-has-border={hasBorders ? "true" : undefined}
                data-testid={`word-doc-para-${block.blockId}`}
              >
                {listMarker ? (
                  <span
                    className="word-doc-list-marker"
                    contentEditable={false}
                    aria-hidden="true"
                  >
                    {listMarker}
                  </span>
                ) : null}
                {runNodes.length > 0 ? (
                  runNodes
                ) : (
                  <br data-word-placeholder="true" />
                )}
                {showFormattingMarks ? (
                  <span
                    className="word-doc-pilcrow"
                    contentEditable={false}
                    aria-hidden="true"
                  >
                    {"\u00B6"}
                  </span>
                ) : null}
              </p>
            </Fragment>
          );
        })}
      </div>

      {remoteOverlays.length > 0 ? (
        <div
          className="word-doc-remote-overlay"
          contentEditable={false}
          aria-hidden="true"
          data-testid={`word-doc-remote-cursors-${storyId}`}
        >
          {remoteOverlays.map((peer) => (
            <div key={peer.clientId}>
              {peer.rects.map((rect, idx) => (
                <div
                  key={idx}
                  className="word-doc-remote-selection"
                  style={
                    {
                      "--word-sel-x": `${rect.xPt}pt`,
                      "--word-sel-y": `${rect.yPt}pt`,
                      "--word-sel-w": `${rect.wPt}pt`,
                      "--word-sel-h": `${rect.hPt}pt`,
                      "--word-peer-color": peer.color,
                    } as CssVarsStyle
                  }
                />
              ))}
              {peer.caret ? (
                <div
                  className="word-doc-remote-caret"
                  data-testid={`word-doc-remote-caret-${peer.clientId}`}
                  style={
                    {
                      "--word-caret-x": `${peer.caret.xPt}pt`,
                      "--word-caret-y": `${peer.caret.yPt}pt`,
                      "--word-caret-h": `${peer.caret.hPt}pt`,
                      "--word-peer-color": peer.color,
                    } as CssVarsStyle
                  }
                >
                  <span className="word-doc-remote-caret-label">
                    {peer.name}
                  </span>
                </div>
              ) : null}
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}
