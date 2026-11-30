// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

/**
 * Pure canonical document model and flat-offset editing operations for the
 * bounded inline Database RichText contract.
 *
 * Mirrors the authoritative Rust schema in
 * `server/crates/application/src/database/editing/rules.rs`:
 * - Nodes: `doc` -> `paragraph`+ -> (`text` | `hardBreak`)*
 * - Marks: `bold`, `italic`, `strike`, `code`, `link` (`{ href }` with
 *   `http:`, `https:`, or `mailto:` protocol allowlist).
 *
 * Linear offsets are measured in UTF-16 code units to align 1:1 with DOM
 * `Text.length` and Selection offsets; character/word/line deletions respect
 * `Intl.Segmenter` grapheme and word boundaries so multi-code-unit emoji and
 * combining sequences are never split into lone surrogates.
 */

export type MyoxusRichTextFormatMarkType =
  "bold" | "italic" | "strike" | "code";
export type MyoxusRichTextMarkType = MyoxusRichTextFormatMarkType | "link";

export type MyoxusRichTextMark = {
  type: string;
  attrs?: Record<string, unknown>;
};

export type MyoxusRichTextNode = {
  type?: string;
  attrs?: Record<string, unknown>;
  content?: MyoxusRichTextNode[];
  marks?: MyoxusRichTextMark[];
  text?: string;
};

export type MyoxusRichTextDocument = MyoxusRichTextNode;

export type CanonicalRichTextMark =
  | { type: MyoxusRichTextFormatMarkType }
  | { type: "link"; attrs: { href: string } };

export type CanonicalInlineNode =
  | { type: "hardBreak" }
  | { type: "text"; text: string; marks?: CanonicalRichTextMark[] };

export type CanonicalParagraphNode = {
  type: "paragraph";
  content?: CanonicalInlineNode[];
};

export type CanonicalRichTextDocument = {
  type: "doc";
  content: CanonicalParagraphNode[];
};

export type RichTextSelection = {
  anchor: number;
  focus: number;
};

export type RichTextDeleteGranularity = "character" | "word" | "line";

export type RichTextEditResult = {
  doc: CanonicalRichTextDocument;
  selection: RichTextSelection;
  changed: boolean;
};

const FORMAT_MARK_SET = new Set<string>(["bold", "italic", "strike", "code"]);
const MARK_ORDER: readonly MyoxusRichTextMarkType[] = [
  "bold",
  "italic",
  "strike",
  "code",
  "link",
];
const ALLOWED_LINK_PROTOCOLS = new Set(["http:", "https:", "mailto:"]);

const graphemeSegmenter =
  typeof Intl !== "undefined" && typeof Intl.Segmenter === "function"
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : null;
const wordSegmenter =
  typeof Intl !== "undefined" && typeof Intl.Segmenter === "function"
    ? new Intl.Segmenter(undefined, { granularity: "word" })
    : null;

export const EMPTY_RICH_TEXT_DOCUMENT: CanonicalRichTextDocument = {
  type: "doc",
  content: [{ type: "paragraph" }],
};

/**
 * Validates and normalizes a RichText link URL against the server protocol
 * allowlist (`http:`, `https:`, `mailto:` with non-empty recipient).
 */
export function normalizeRichTextLinkHref(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  if (!ALLOWED_LINK_PROTOCOLS.has(parsed.protocol)) {
    return null;
  }
  if (parsed.protocol === "mailto:") {
    const recipient = parsed.pathname.trim();
    if (!recipient) return null;
  }
  return parsed.toString();
}

function ownStringProperty(value: unknown, key: string): string | undefined {
  if (!value || typeof value !== "object") return undefined;
  if (!Object.hasOwn(value, key)) return undefined;
  const candidate = (value as Record<string, unknown>)[key];
  return typeof candidate === "string" ? candidate : undefined;
}

function canonicalizeMarks(
  rawMarks: unknown,
): CanonicalRichTextMark[] | undefined {
  if (!Array.isArray(rawMarks) || rawMarks.length === 0) return undefined;
  const seen = new Set<string>();
  const result: CanonicalRichTextMark[] = [];
  for (const candidate of rawMarks) {
    if (!candidate || typeof candidate !== "object") continue;
    const markType = ownStringProperty(candidate, "type");
    if (!markType || seen.has(markType)) continue;
    if (FORMAT_MARK_SET.has(markType)) {
      seen.add(markType);
      result.push({ type: markType as MyoxusRichTextFormatMarkType });
      continue;
    }
    if (markType === "link") {
      const attrs = Object.hasOwn(candidate, "attrs")
        ? (candidate as Record<string, unknown>).attrs
        : undefined;
      const href = normalizeRichTextLinkHref(ownStringProperty(attrs, "href"));
      if (href) {
        seen.add("link");
        result.push({ type: "link", attrs: { href } });
      }
    }
  }
  return result.length > 0 ? result : undefined;
}

export function marksEqual(
  left: readonly CanonicalRichTextMark[] | undefined,
  right: readonly CanonicalRichTextMark[] | undefined,
): boolean {
  const a = left ?? [];
  const b = right ?? [];
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    const ma = a[i]!;
    const mb = b[i]!;
    if (ma.type !== mb.type) return false;
    if (ma.type === "link" && mb.type === "link") {
      if (ma.attrs.href !== mb.attrs.href) return false;
    }
  }
  return true;
}

function normalizeParagraphChildren(
  nodes: readonly CanonicalInlineNode[],
): CanonicalInlineNode[] {
  const merged: CanonicalInlineNode[] = [];
  for (const node of nodes) {
    if (node.type === "hardBreak") {
      merged.push({ type: "hardBreak" });
      continue;
    }
    if (node.text.length === 0) continue;
    const marks = node.marks?.length ? node.marks : undefined;
    const prev = merged[merged.length - 1];
    if (prev && prev.type === "text" && marksEqual(prev.marks, marks)) {
      prev.text += node.text;
    } else if (marks) {
      merged.push({ type: "text", text: node.text, marks: cloneMarks(marks) });
    } else {
      merged.push({ type: "text", text: node.text });
    }
  }
  return merged;
}

function buildParagraph(
  children: readonly CanonicalInlineNode[],
): CanonicalParagraphNode {
  const normalized = normalizeParagraphChildren(children);
  return normalized.length > 0
    ? { type: "paragraph", content: normalized }
    : { type: "paragraph" };
}

export function cloneMarks(
  marks: readonly CanonicalRichTextMark[] | undefined,
): CanonicalRichTextMark[] {
  if (!marks || marks.length === 0) return [];
  return marks.map((mark) =>
    mark.type === "link"
      ? { type: "link", attrs: { href: mark.attrs.href } }
      : { type: mark.type },
  );
}

function sortCanonicalMarks(
  marks: readonly CanonicalRichTextMark[],
): CanonicalRichTextMark[] {
  const unique = new Map<MyoxusRichTextMarkType, CanonicalRichTextMark>();
  for (const mark of marks) {
    unique.set(
      mark.type,
      mark.type === "link"
        ? { type: "link", attrs: { href: mark.attrs.href } }
        : { type: mark.type },
    );
  }
  const ordered: CanonicalRichTextMark[] = [];
  for (const kind of MARK_ORDER) {
    const found = unique.get(kind);
    if (found) ordered.push(found);
  }
  return ordered;
}

/**
 * Strips unsupported nodes, unknown/hostile attributes, empty text nodes,
 * empty `content`/`marks` arrays, and duplicate marks so emitted documents
 * satisfy `rules.rs` and deep-equality dirty checks cleanly.
 */
export function canonicalRichTextDocument(
  value: MyoxusRichTextDocument | null | undefined,
): CanonicalRichTextDocument {
  if (!value || typeof value !== "object") {
    return { type: "doc", content: [{ type: "paragraph" }] };
  }
  const rawParagraphs =
    Object.hasOwn(value, "content") && Array.isArray(value.content)
      ? value.content
      : [];
  const paragraphs: CanonicalParagraphNode[] = [];

  for (const rawParagraph of rawParagraphs) {
    if (!rawParagraph || typeof rawParagraph !== "object") continue;
    if (ownStringProperty(rawParagraph, "type") !== "paragraph") continue;
    const rawChildren =
      Object.hasOwn(rawParagraph, "content") &&
      Array.isArray(rawParagraph.content)
        ? rawParagraph.content
        : [];
    const inlineNodes: CanonicalInlineNode[] = [];
    for (const child of rawChildren) {
      if (!child || typeof child !== "object") continue;
      const childType = ownStringProperty(child, "type");
      if (childType === "hardBreak") {
        inlineNodes.push({ type: "hardBreak" });
        continue;
      }
      if (childType === "text") {
        const text = ownStringProperty(child, "text");
        if (!text) continue;
        const marks = Object.hasOwn(child, "marks")
          ? canonicalizeMarks((child as Record<string, unknown>).marks)
          : undefined;
        inlineNodes.push(
          marks ? { type: "text", text, marks } : { type: "text", text },
        );
      }
    }
    paragraphs.push(buildParagraph(inlineNodes));
  }

  if (paragraphs.length === 0) {
    paragraphs.push({ type: "paragraph" });
  }
  return { type: "doc", content: paragraphs };
}

type FlatUnit =
  | { kind: "char"; char: string; marks: CanonicalRichTextMark[] }
  | { kind: "hardBreak" }
  | { kind: "paragraphBreak" };

function flattenDocument(doc: CanonicalRichTextDocument): FlatUnit[] {
  const units: FlatUnit[] = [];
  doc.content.forEach((paragraph, paragraphIndex) => {
    if (paragraphIndex > 0) {
      units.push({ kind: "paragraphBreak" });
    }
    for (const child of paragraph.content ?? []) {
      if (child.type === "hardBreak") {
        units.push({ kind: "hardBreak" });
      } else {
        const marks = cloneMarks(child.marks);
        for (let i = 0; i < child.text.length; i += 1) {
          units.push({ kind: "char", char: child.text.charAt(i), marks });
        }
      }
    }
  });
  return units;
}

function unflattenUnits(units: readonly FlatUnit[]): CanonicalRichTextDocument {
  const paragraphs: CanonicalParagraphNode[] = [];
  let current: CanonicalInlineNode[] = [];

  for (const unit of units) {
    if (unit.kind === "paragraphBreak") {
      paragraphs.push(buildParagraph(current));
      current = [];
    } else if (unit.kind === "hardBreak") {
      current.push({ type: "hardBreak" });
    } else {
      current.push(
        unit.marks.length > 0
          ? { type: "text", text: unit.char, marks: unit.marks }
          : { type: "text", text: unit.char },
      );
    }
  }
  paragraphs.push(buildParagraph(current));
  return { type: "doc", content: paragraphs };
}

export function getDocumentLength(doc: CanonicalRichTextDocument): number {
  let length = 0;
  doc.content.forEach((paragraph, index) => {
    if (index > 0) length += 1;
    for (const child of paragraph.content ?? []) {
      length += child.type === "hardBreak" ? 1 : child.text.length;
    }
  });
  return length;
}

export function extractPlainTextInRange(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
): string {
  const units = flattenDocument(doc);
  const { from, to } = selectionBounds(clampSelection(selection, units.length));
  let out = "";
  for (let i = from; i < to; i += 1) {
    const unit = units[i];
    if (!unit) continue;
    out += unit.kind === "char" ? unit.char : "\n";
  }
  return out;
}

export function clampSelection(
  selection: RichTextSelection,
  docLength: number,
): RichTextSelection {
  const clamp = (offset: number) =>
    Math.max(0, Math.min(docLength, Math.floor(offset)));
  return {
    anchor: clamp(selection.anchor),
    focus: clamp(selection.focus),
  };
}

export function selectionBounds(selection: RichTextSelection): {
  from: number;
  to: number;
  collapsed: boolean;
} {
  const from = Math.min(selection.anchor, selection.focus);
  const to = Math.max(selection.anchor, selection.focus);
  return { from, to, collapsed: from === to };
}

export function insertTextAt(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
  rawText: string,
  marks: readonly CanonicalRichTextMark[] = [],
): RichTextEditResult {
  const normalizedText = rawText.replace(/\r\n?/g, "\n");
  const units = flattenDocument(doc);
  const { from, to, collapsed } = selectionBounds(
    clampSelection(selection, units.length),
  );
  if (normalizedText.length === 0 && collapsed) {
    return { doc, selection: { anchor: from, focus: from }, changed: false };
  }

  const cleanMarks = sortCanonicalMarks(marks);
  const inserted: FlatUnit[] = [];
  for (let i = 0; i < normalizedText.length; i += 1) {
    const ch = normalizedText.charAt(i);
    if (ch === "\n") {
      inserted.push({ kind: "paragraphBreak" });
    } else {
      inserted.push({ kind: "char", char: ch, marks: cloneMarks(cleanMarks) });
    }
  }

  const nextUnits = [...units.slice(0, from), ...inserted, ...units.slice(to)];
  const caret = from + inserted.length;
  return {
    doc: unflattenUnits(nextUnits),
    selection: { anchor: caret, focus: caret },
    changed: true,
  };
}

/**
 * Inserts a canonical rich-text fragment (e.g., parsed from sanitized HTML
 * clipboard data) at the current selection, preserving allowed marks and
 * paragraph boundaries.
 */
export function insertDocumentFragmentAt(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
  fragment: CanonicalRichTextDocument,
): RichTextEditResult {
  const canonicalFragment = canonicalRichTextDocument(fragment);
  const insertedUnits = flattenDocument(canonicalFragment);
  const units = flattenDocument(doc);
  const { from, to, collapsed } = selectionBounds(
    clampSelection(selection, units.length),
  );
  if (insertedUnits.length === 0 && collapsed) {
    return { doc, selection: { anchor: from, focus: from }, changed: false };
  }
  const nextUnits = [
    ...units.slice(0, from),
    ...insertedUnits,
    ...units.slice(to),
  ];
  const caret = from + insertedUnits.length;
  return {
    doc: unflattenUnits(nextUnits),
    selection: { anchor: caret, focus: caret },
    changed: true,
  };
}

function findContiguousTextRunBounds(
  units: readonly FlatUnit[],
  offset: number,
): { runStart: number; runEnd: number; text: string } {
  let runStart = offset;
  while (runStart > 0 && units[runStart - 1]?.kind === "char") {
    runStart -= 1;
  }
  let runEnd = offset;
  while (runEnd < units.length && units[runEnd]?.kind === "char") {
    runEnd += 1;
  }
  let text = "";
  for (let i = runStart; i < runEnd; i += 1) {
    const unit = units[i];
    if (unit?.kind === "char") text += unit.char;
  }
  return { runStart, runEnd, text };
}

function findGraphemeStepBackward(text: string, localOffset: number): number {
  if (localOffset <= 0) return 0;
  if (graphemeSegmenter) {
    let prevBoundary = 0;
    for (const seg of graphemeSegmenter.segment(text)) {
      if (seg.index >= localOffset) break;
      prevBoundary = seg.index;
    }
    return prevBoundary;
  }
  // Fallback: avoid splitting UTF-16 surrogate pair.
  const low = text.charCodeAt(localOffset - 1);
  if (localOffset >= 2 && low >= 0xdc00 && low <= 0xdfff) {
    const high = text.charCodeAt(localOffset - 2);
    if (high >= 0xd800 && high <= 0xdbff) {
      return localOffset - 2;
    }
  }
  return localOffset - 1;
}

function findGraphemeStepForward(text: string, localOffset: number): number {
  if (localOffset >= text.length) return text.length;
  if (graphemeSegmenter) {
    for (const seg of graphemeSegmenter.segment(text)) {
      const end = seg.index + seg.segment.length;
      if (end > localOffset) return end;
    }
    return text.length;
  }
  const high = text.charCodeAt(localOffset);
  if (localOffset + 1 < text.length && high >= 0xd800 && high <= 0xdbff) {
    const low = text.charCodeAt(localOffset + 1);
    if (low >= 0xdc00 && low <= 0xdfff) {
      return localOffset + 2;
    }
  }
  return localOffset + 1;
}

function findWordStepBackward(text: string, localOffset: number): number {
  if (localOffset <= 0) return 0;
  if (wordSegmenter) {
    const segments = Array.from(wordSegmenter.segment(text)).filter(
      (seg) => seg.index < localOffset,
    );
    if (segments.length === 0) return 0;
    let idx = segments.length - 1;
    // Skip trailing whitespace before the word to delete.
    while (idx > 0 && /^\s+$/.test(segments[idx]!.segment)) {
      idx -= 1;
    }
    return segments[idx]!.index;
  }
  const before = text.slice(0, localOffset);
  const trimmedEnd = before.replace(/\s+$/, "");
  const match = trimmedEnd.match(/[^\s]+$/);
  return match ? trimmedEnd.length - match[0].length : 0;
}

function findWordStepForward(text: string, localOffset: number): number {
  if (localOffset >= text.length) return text.length;
  if (wordSegmenter) {
    const segments = Array.from(wordSegmenter.segment(text)).filter(
      (seg) => seg.index + seg.segment.length > localOffset,
    );
    if (segments.length === 0) return text.length;
    let idx = 0;
    // Skip leading whitespace before the word to delete.
    while (idx < segments.length - 1 && /^\s+$/.test(segments[idx]!.segment)) {
      idx += 1;
    }
    const target = segments[idx]!;
    return target.index + target.segment.length;
  }
  const after = text.slice(localOffset);
  const match = after.match(/^\s*[^\s]+/);
  return match ? localOffset + match[0].length : text.length;
}

export function deleteSelection(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
  direction: "backward" | "forward",
  granularity: RichTextDeleteGranularity = "character",
): RichTextEditResult {
  const units = flattenDocument(doc);
  const { from, to, collapsed } = selectionBounds(
    clampSelection(selection, units.length),
  );

  let deleteFrom = from;
  let deleteTo = to;
  if (collapsed) {
    if (direction === "backward") {
      if (from === 0) {
        return { doc, selection: { anchor: 0, focus: 0 }, changed: false };
      }
      const prevUnit = units[from - 1];
      if (!prevUnit || prevUnit.kind !== "char") {
        deleteFrom = from - 1;
        deleteTo = from;
      } else {
        const { runStart, text } = findContiguousTextRunBounds(units, from);
        const local = from - runStart;
        if (granularity === "line") {
          deleteFrom = runStart;
        } else if (granularity === "word") {
          deleteFrom = runStart + findWordStepBackward(text, local);
        } else {
          deleteFrom = runStart + findGraphemeStepBackward(text, local);
        }
        deleteTo = from;
      }
    } else {
      if (to >= units.length) {
        return { doc, selection: { anchor: to, focus: to }, changed: false };
      }
      const nextUnit = units[to];
      if (!nextUnit || nextUnit.kind !== "char") {
        deleteFrom = to;
        deleteTo = to + 1;
      } else {
        const { runStart, runEnd, text } = findContiguousTextRunBounds(
          units,
          to,
        );
        const local = to - runStart;
        deleteFrom = to;
        if (granularity === "line") {
          deleteTo = runEnd;
        } else if (granularity === "word") {
          deleteTo = runStart + findWordStepForward(text, local);
        } else {
          deleteTo = runStart + findGraphemeStepForward(text, local);
        }
      }
    }
  }

  const nextUnits = [...units.slice(0, deleteFrom), ...units.slice(deleteTo)];
  return {
    doc: unflattenUnits(nextUnits),
    selection: { anchor: deleteFrom, focus: deleteFrom },
    changed: true,
  };
}

export function splitParagraphAt(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
): RichTextEditResult {
  const units = flattenDocument(doc);
  const { from, to } = selectionBounds(clampSelection(selection, units.length));
  const nextUnits: FlatUnit[] = [
    ...units.slice(0, from),
    { kind: "paragraphBreak" },
    ...units.slice(to),
  ];
  const caret = from + 1;
  return {
    doc: unflattenUnits(nextUnits),
    selection: { anchor: caret, focus: caret },
    changed: true,
  };
}

export function insertHardBreakAt(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
): RichTextEditResult {
  const units = flattenDocument(doc);
  const { from, to } = selectionBounds(clampSelection(selection, units.length));
  const nextUnits: FlatUnit[] = [
    ...units.slice(0, from),
    { kind: "hardBreak" },
    ...units.slice(to),
  ];
  const caret = from + 1;
  return {
    doc: unflattenUnits(nextUnits),
    selection: { anchor: caret, focus: caret },
    changed: true,
  };
}

export function getActiveMarksState(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
  storedMarks: readonly CanonicalRichTextMark[] | null,
): {
  activeFormatMarks: Set<MyoxusRichTextFormatMarkType>;
  activeLinkHref: string | null;
  hasAnyLink: boolean;
  typingMarks: CanonicalRichTextMark[];
} {
  const units = flattenDocument(doc);
  const { from, to, collapsed } = selectionBounds(
    clampSelection(selection, units.length),
  );

  if (collapsed) {
    const baseMarks =
      storedMarks !== null
        ? cloneMarks(storedMarks)
        : deriveCollapsedCaretMarks(units, from);
    const activeFormatMarks = new Set<MyoxusRichTextFormatMarkType>();
    let activeLinkHref: string | null = null;
    for (const mark of baseMarks) {
      if (mark.type === "link") {
        activeLinkHref = mark.attrs.href;
      } else {
        activeFormatMarks.add(mark.type);
      }
    }
    if (activeLinkHref === null) {
      const span = findLinkSpanAt(units, from);
      if (span) activeLinkHref = span.href;
    }
    return {
      activeFormatMarks,
      activeLinkHref,
      hasAnyLink: activeLinkHref !== null,
      typingMarks: baseMarks,
    };
  }

  const charUnits: Extract<FlatUnit, { kind: "char" }>[] = [];
  for (let i = from; i < to; i += 1) {
    const unit = units[i];
    if (unit?.kind === "char") charUnits.push(unit);
  }

  const activeFormatMarks = new Set<MyoxusRichTextFormatMarkType>();
  let activeLinkHref: string | null = null;
  let hasAnyLink = false;

  if (charUnits.length > 0) {
    for (const formatMark of ["bold", "italic", "strike", "code"] as const) {
      if (
        charUnits.every((unit) =>
          unit.marks.some((mark) => mark.type === formatMark),
        )
      ) {
        activeFormatMarks.add(formatMark);
      }
    }
    const firstEncounteredLink = charUnits
      .map((u) => u.marks.find((m) => m.type === "link"))
      .find((m): m is { type: "link"; attrs: { href: string } } =>
        Boolean(m && m.type === "link"),
      );
    hasAnyLink = Boolean(firstEncounteredLink);
    const firstLink = charUnits[0]!.marks.find((m) => m.type === "link");
    if (
      firstLink?.type === "link" &&
      charUnits.every((unit) =>
        unit.marks.some(
          (m) => m.type === "link" && m.attrs.href === firstLink.attrs.href,
        ),
      )
    ) {
      activeLinkHref = firstLink.attrs.href;
    } else if (firstEncounteredLink) {
      // Pre-fill popover with the first intersected link if the user edits a partial/multi-link range.
      activeLinkHref = firstEncounteredLink.attrs.href;
    }
  }

  const typingMarks: CanonicalRichTextMark[] = [];
  for (const formatMark of ["bold", "italic", "strike", "code"] as const) {
    if (activeFormatMarks.has(formatMark)) {
      typingMarks.push({ type: formatMark });
    }
  }
  return { activeFormatMarks, activeLinkHref, hasAnyLink, typingMarks };
}

function deriveCollapsedCaretMarks(
  units: readonly FlatUnit[],
  offset: number,
): CanonicalRichTextMark[] {
  const before = offset > 0 ? units[offset - 1] : undefined;
  const after = offset < units.length ? units[offset] : undefined;
  if (before?.kind === "char") {
    return before.marks.filter((mark) => {
      if (mark.type !== "link") return true;
      return (
        after?.kind === "char" &&
        after.marks.some(
          (m) => m.type === "link" && m.attrs.href === mark.attrs.href,
        )
      );
    });
  }
  if (after?.kind === "char") {
    return after.marks.filter((mark) => mark.type !== "link");
  }
  return [];
}

function findLinkSpanAt(
  units: readonly FlatUnit[],
  offset: number,
): { from: number; to: number; href: string } | null {
  let probe = -1;
  const atOffset = offset < units.length ? units[offset] : undefined;
  const beforeOffset = offset > 0 ? units[offset - 1] : undefined;
  if (
    atOffset?.kind === "char" &&
    atOffset.marks.some((m) => m.type === "link")
  ) {
    probe = offset;
  } else if (
    beforeOffset?.kind === "char" &&
    beforeOffset.marks.some((m) => m.type === "link")
  ) {
    probe = offset - 1;
  }
  if (probe < 0) return null;
  const target = (
    units[probe] as Extract<FlatUnit, { kind: "char" }>
  ).marks.find((m) => m.type === "link");
  if (!target || target.type !== "link") return null;

  let start = probe;
  while (start > 0) {
    const prev = units[start - 1];
    if (
      prev?.kind === "char" &&
      prev.marks.some(
        (m) => m.type === "link" && m.attrs.href === target.attrs.href,
      )
    ) {
      start -= 1;
    } else {
      break;
    }
  }
  let end = probe + 1;
  while (end < units.length) {
    const next = units[end];
    if (
      next?.kind === "char" &&
      next.marks.some(
        (m) => m.type === "link" && m.attrs.href === target.attrs.href,
      )
    ) {
      end += 1;
    } else {
      break;
    }
  }
  return { from: start, to: end, href: target.attrs.href };
}

export function toggleFormatMarkOnSelection(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
  markType: MyoxusRichTextFormatMarkType,
): RichTextEditResult {
  const units = flattenDocument(doc);
  const clamped = clampSelection(selection, units.length);
  const { from, to, collapsed } = selectionBounds(clamped);
  if (collapsed) {
    return { doc, selection: clamped, changed: false };
  }

  let hasChar = false;
  let allHaveMark = true;
  for (let i = from; i < to; i += 1) {
    const unit = units[i];
    if (unit?.kind === "char") {
      hasChar = true;
      if (!unit.marks.some((m) => m.type === markType)) {
        allHaveMark = false;
      }
    }
  }
  if (!hasChar) {
    return { doc, selection: clamped, changed: false };
  }

  const nextUnits = units.map((unit, idx) => {
    if (idx < from || idx >= to || unit.kind !== "char") return unit;
    const filtered = unit.marks.filter((m) => m.type !== markType);
    const nextMarks = allHaveMark
      ? filtered
      : sortCanonicalMarks([...filtered, { type: markType }]);
    return { ...unit, marks: nextMarks };
  });

  return {
    doc: unflattenUnits(nextUnits),
    selection: clamped,
    changed: true,
  };
}

export function setLinkOnSelection(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
  rawHref: string,
): RichTextEditResult & { invalidUrl?: boolean } {
  const normalized = normalizeRichTextLinkHref(rawHref);
  const units = flattenDocument(doc);
  const clamped = clampSelection(selection, units.length);
  if (!normalized) {
    return { doc, selection: clamped, changed: false, invalidUrl: true };
  }
  const { from, to, collapsed } = selectionBounds(clamped);
  const linkMark: CanonicalRichTextMark = {
    type: "link",
    attrs: { href: normalized },
  };

  if (collapsed) {
    const existingSpan = findLinkSpanAt(units, from);
    if (existingSpan) {
      const nextUnits = units.map((unit, idx) => {
        if (
          idx < existingSpan.from ||
          idx >= existingSpan.to ||
          unit.kind !== "char"
        ) {
          return unit;
        }
        const withoutLink = unit.marks.filter((m) => m.type !== "link");
        return {
          ...unit,
          marks: sortCanonicalMarks([...withoutLink, linkMark]),
        };
      });
      return {
        doc: unflattenUnits(nextUnits),
        selection: clamped,
        changed: true,
      };
    }
    return insertTextAt(doc, clamped, normalized, [linkMark]);
  }

  let hasChar = false;
  const nextUnits = units.map((unit, idx) => {
    if (idx < from || idx >= to || unit.kind !== "char") return unit;
    hasChar = true;
    const withoutLink = unit.marks.filter((m) => m.type !== "link");
    return {
      ...unit,
      marks: sortCanonicalMarks([...withoutLink, linkMark]),
    };
  });
  if (!hasChar) {
    return { doc, selection: clamped, changed: false };
  }
  return {
    doc: unflattenUnits(nextUnits),
    selection: clamped,
    changed: true,
  };
}

export function unsetLinkOnSelection(
  doc: CanonicalRichTextDocument,
  selection: RichTextSelection,
): RichTextEditResult {
  const units = flattenDocument(doc);
  const clamped = clampSelection(selection, units.length);
  const { from, to, collapsed } = selectionBounds(clamped);

  let rangeFrom = from;
  let rangeTo = to;
  if (collapsed) {
    const existingSpan = findLinkSpanAt(units, from);
    if (!existingSpan) {
      return { doc, selection: clamped, changed: false };
    }
    rangeFrom = existingSpan.from;
    rangeTo = existingSpan.to;
  }

  let changed = false;
  const nextUnits = units.map((unit, idx) => {
    if (idx < rangeFrom || idx >= rangeTo || unit.kind !== "char") return unit;
    const withoutLink = unit.marks.filter((m) => m.type !== "link");
    if (withoutLink.length !== unit.marks.length) {
      changed = true;
      return { ...unit, marks: withoutLink };
    }
    return unit;
  });

  if (!changed) {
    return { doc, selection: clamped, changed: false };
  }
  return {
    doc: unflattenUnits(nextUnits),
    selection: clamped,
    changed: true,
  };
}
