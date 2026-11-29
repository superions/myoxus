// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  type CanonicalInlineNode,
  type CanonicalParagraphNode,
  type CanonicalRichTextDocument,
  type CanonicalRichTextMark,
  type MyoxusRichTextFormatMarkType,
  type RichTextSelection,
  canonicalRichTextDocument,
  clampSelection,
  normalizeRichTextLinkHref,
} from "./model";

export type RichTextKeyCommand =
  | { kind: "select-all" }
  | { kind: "move-boundary"; edge: "start" | "end"; extend: boolean }
  | { kind: "delete"; direction: "backward" | "forward" }
  | { kind: "split-paragraph" }
  | { kind: "insert-hard-break" }
  | { kind: "toggle-mark"; mark: MyoxusRichTextFormatMarkType }
  | { kind: "undo" }
  | { kind: "redo" };

function isPlaceholderBr(node: Node): boolean {
  if (node.nodeType !== Node.ELEMENT_NODE) return false;
  const el = node as Element;
  return (
    el.tagName === "BR" &&
    (el.hasAttribute("data-rt-empty") || el.hasAttribute("data-rt-trailing"))
  );
}

function isHardBreakElement(node: Node): boolean {
  if (node.nodeType !== Node.ELEMENT_NODE) return false;
  const el = node as Element;
  return el.tagName === "BR" && !isPlaceholderBr(el);
}

function getParagraphElements(root: HTMLElement): HTMLElement[] {
  return Array.from(
    root.querySelectorAll<HTMLElement>(":scope > p[data-rt-p]"),
  );
}

function measureNodeLength(node: Node): number {
  if (node.nodeType === Node.TEXT_NODE) {
    return (node as Text).data.length;
  }
  if (node.nodeType !== Node.ELEMENT_NODE) return 0;
  if (isPlaceholderBr(node)) return 0;
  if (isHardBreakElement(node)) return 1;
  let total = 0;
  for (let child = node.firstChild; child; child = child.nextSibling) {
    total += measureNodeLength(child);
  }
  return total;
}

function domPointToLinearOffset(
  root: HTMLElement,
  targetNode: Node,
  targetOffset: number,
): number | null {
  if (targetNode !== root && !root.contains(targetNode)) return null;

  const paragraphs = getParagraphElements(root);
  if (paragraphs.length === 0) return 0;

  if (targetNode === root) {
    let offset = 0;
    const limit = Math.min(targetOffset, root.childNodes.length);
    for (let i = 0; i < limit; i += 1) {
      const child = root.childNodes[i]!;
      const pIdx = paragraphs.indexOf(child as HTMLElement);
      if (pIdx > 0) offset += 1;
      offset += measureNodeLength(child);
    }
    return offset;
  }

  let running = 0;
  for (let pIndex = 0; pIndex < paragraphs.length; pIndex += 1) {
    if (pIndex > 0) running += 1;
    const p = paragraphs[pIndex]!;
    if (targetNode === p || p.contains(targetNode)) {
      const inside = offsetWithinContainer(p, targetNode, targetOffset);
      return running + (inside ?? measureNodeLength(p));
    }
    running += measureNodeLength(p);
  }
  return running;
}

function offsetWithinContainer(
  container: Node,
  targetNode: Node,
  targetOffset: number,
): number | null {
  if (container === targetNode) {
    if (container.nodeType === Node.TEXT_NODE) {
      return Math.min(targetOffset, (container as Text).data.length);
    }
    let offset = 0;
    const limit = Math.min(targetOffset, container.childNodes.length);
    for (let i = 0; i < limit; i += 1) {
      offset += measureNodeLength(container.childNodes[i]!);
    }
    return offset;
  }

  let offset = 0;
  for (let child = container.firstChild; child; child = child.nextSibling) {
    if (child === targetNode || child.contains(targetNode)) {
      const nested = offsetWithinContainer(child, targetNode, targetOffset);
      if (nested !== null) return offset + nested;
    }
    offset += measureNodeLength(child);
  }
  return null;
}

/**
 * Reads the current browser selection inside `root` as linear offsets.
 * Falls back to `fallbackSelection` (typically document end) when the browser
 * selection is absent or sits outside `root` (e.g., synthetic paste events).
 */
export function readDomSelection(
  root: HTMLElement | null,
  docLength: number,
  fallbackSelection: RichTextSelection,
): RichTextSelection {
  const clampedFallback = clampSelection(fallbackSelection, docLength);
  if (!root || typeof window === "undefined") return clampedFallback;

  const domSel = window.getSelection();
  if (!domSel || domSel.rangeCount === 0) return clampedFallback;
  const { anchorNode, anchorOffset, focusNode, focusOffset } = domSel;
  if (!anchorNode || !focusNode) return clampedFallback;
  if (!root.contains(anchorNode) || !root.contains(focusNode)) {
    return clampedFallback;
  }

  const anchor = domPointToLinearOffset(root, anchorNode, anchorOffset);
  const focus = domPointToLinearOffset(root, focusNode, focusOffset);
  if (anchor === null || focus === null) return clampedFallback;
  return clampSelection({ anchor, focus }, docLength);
}

type DomPoint = { node: Node; offset: number };

function linearOffsetToDomPoint(
  root: HTMLElement,
  targetOffset: number,
): DomPoint | null {
  const paragraphs = getParagraphElements(root);
  if (paragraphs.length === 0) {
    return { node: root, offset: 0 };
  }

  let remaining = Math.max(0, targetOffset);
  for (let pIndex = 0; pIndex < paragraphs.length; pIndex += 1) {
    const p = paragraphs[pIndex]!;
    const pLen = measureNodeLength(p);
    if (remaining <= pLen) {
      return resolvePointInParagraph(p, remaining);
    }
    remaining -= pLen;
    if (pIndex < paragraphs.length - 1) {
      remaining -= 1; // paragraph break
    }
  }

  const lastP = paragraphs[paragraphs.length - 1]!;
  return resolvePointInParagraph(lastP, measureNodeLength(lastP));
}

function resolvePointInParagraph(
  paragraph: HTMLElement,
  localOffset: number,
): DomPoint {
  const paragraphLength = measureNodeLength(paragraph);
  if (paragraphLength === 0) {
    return { node: paragraph, offset: 0 };
  }

  let cursor = 0;
  let lastPoint: DomPoint = { node: paragraph, offset: 0 };

  const walker = document.createTreeWalker(
    paragraph,
    NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT,
  );
  let current = walker.nextNode();
  while (current) {
    if (current.nodeType === Node.TEXT_NODE) {
      const textNode = current as Text;
      const len = textNode.data.length;
      if (localOffset <= cursor + len) {
        return { node: textNode, offset: localOffset - cursor };
      }
      cursor += len;
      lastPoint = { node: textNode, offset: len };
    } else if (isHardBreakElement(current)) {
      const parent = current.parentNode ?? paragraph;
      const childIdx = Array.prototype.indexOf.call(parent.childNodes, current);
      if (localOffset === cursor) {
        return { node: parent, offset: childIdx };
      }
      cursor += 1;
      lastPoint = { node: parent, offset: childIdx + 1 };
      if (localOffset === cursor) {
        // Prefer placing caret at start of immediately following text node if one exists
        const nextText = findLeadingTextNode(current.nextSibling);
        return nextText ? { node: nextText, offset: 0 } : lastPoint;
      }
    }
    current = walker.nextNode();
  }

  return lastPoint;
}

function findLeadingTextNode(start: Node | null): Text | null {
  let node = start;
  while (node) {
    if (node.nodeType === Node.TEXT_NODE) return node as Text;
    if (node.nodeType === Node.ELEMENT_NODE) {
      if (isPlaceholderBr(node) || isHardBreakElement(node)) return null;
      const nested = findLeadingTextNode(node.firstChild);
      if (nested) return nested;
    }
    node = node.nextSibling;
  }
  return null;
}

/**
 * Restores a linear selection into the browser's Selection API when `root`
 * currently holds focus.
 */
export function writeDomSelection(
  root: HTMLElement | null,
  selection: RichTextSelection,
): void {
  if (!root || typeof window === "undefined") return;
  const active = document.activeElement;
  if (active !== root && !root.contains(active)) return;

  const domSel = window.getSelection();
  if (!domSel) return;

  const anchorPoint = linearOffsetToDomPoint(root, selection.anchor);
  const focusPoint = linearOffsetToDomPoint(root, selection.focus);
  if (!anchorPoint || !focusPoint) return;

  try {
    if (typeof domSel.setBaseAndExtent === "function") {
      domSel.setBaseAndExtent(
        anchorPoint.node,
        anchorPoint.offset,
        focusPoint.node,
        focusPoint.offset,
      );
      return;
    }
  } catch {
    // Fall back to Range API (e.g. happy-dom environments)
  }

  try {
    const forward = selection.anchor <= selection.focus;
    const start = forward ? anchorPoint : focusPoint;
    const end = forward ? focusPoint : anchorPoint;
    const range = document.createRange();
    range.setStart(start.node, start.offset);
    range.setEnd(end.node, end.offset);
    domSel.removeAllRanges();
    domSel.addRange(range);
  } catch {
    // Ignore selection sync errors if DOM detached mid-transition
  }
}

/**
 * Classifies keyboard shortcuts owned by the bounded RichText editor.
 * Deliberately returns `null` for `Mod+Enter` and `Escape` (when the link
 * popover is closed) so parent `DatabaseRichTextCell` owns save/cancel.
 */
export function classifyRichTextKeyDown(
  event: Pick<
    KeyboardEvent,
    "altKey" | "ctrlKey" | "key" | "metaKey" | "shiftKey"
  >,
  linkPopoverOpen: boolean,
): RichTextKeyCommand | null {
  const mod = event.metaKey || event.ctrlKey;
  const key = event.key;
  const lower = key.toLowerCase();

  // Pass Mod+Enter and Escape (when link popover is closed) through untouched.
  if (key === "Enter" && mod) return null;
  if (key === "Escape" && !linkPopoverOpen) return null;

  if (mod && !event.altKey) {
    if (lower === "a" && !event.shiftKey) return { kind: "select-all" };
    if (key === "Home") {
      return { kind: "move-boundary", edge: "start", extend: event.shiftKey };
    }
    if (key === "End") {
      return { kind: "move-boundary", edge: "end", extend: event.shiftKey };
    }
    if (lower === "b" && !event.shiftKey) {
      return { kind: "toggle-mark", mark: "bold" };
    }
    if (lower === "i" && !event.shiftKey) {
      return { kind: "toggle-mark", mark: "italic" };
    }
    if ((lower === "s" || lower === "x") && event.shiftKey) {
      return { kind: "toggle-mark", mark: "strike" };
    }
    if (lower === "e" && !event.shiftKey) {
      return { kind: "toggle-mark", mark: "code" };
    }
    if (lower === "z") {
      return event.shiftKey ? { kind: "redo" } : { kind: "undo" };
    }
    if (lower === "y" && !event.shiftKey) {
      return { kind: "redo" };
    }
    return null;
  }

  if (event.altKey) return null;

  if (key === "Backspace") {
    return { kind: "delete", direction: "backward" };
  }
  if (key === "Delete") {
    return { kind: "delete", direction: "forward" };
  }
  if (key === "Enter") {
    return event.shiftKey
      ? { kind: "insert-hard-break" }
      : { kind: "split-paragraph" };
  }
  return null;
}

/**
 * Extracts a canonical document from direct DOM mutations (IME composition end
 * or environments that fire `input` without interceptable `beforeinput`).
 */
export function extractDocumentFromDom(
  root: HTMLElement,
): CanonicalRichTextDocument {
  const paragraphs: CanonicalParagraphNode[] = [];
  const blockNodes = Array.from(root.childNodes);

  let looseInline: CanonicalInlineNode[] = [];
  const flushLoose = () => {
    if (looseInline.length > 0) {
      paragraphs.push({ type: "paragraph", content: looseInline });
      looseInline = [];
    }
  };

  for (const child of blockNodes) {
    if (
      child.nodeType === Node.ELEMENT_NODE &&
      ((child as Element).tagName === "P" ||
        (child as Element).tagName === "DIV")
    ) {
      flushLoose();
      const inline: CanonicalInlineNode[] = [];
      collectInlineNodes(child, [], inline);
      paragraphs.push(
        inline.length > 0
          ? { type: "paragraph", content: inline }
          : { type: "paragraph" },
      );
    } else {
      collectInlineNodes(child, [], looseInline);
    }
  }
  flushLoose();

  return canonicalRichTextDocument({
    type: "doc",
    content: paragraphs.length > 0 ? paragraphs : [{ type: "paragraph" }],
  });
}

function collectInlineNodes(
  node: Node,
  inheritedMarks: readonly CanonicalRichTextMark[],
  out: CanonicalInlineNode[],
): void {
  if (node.nodeType === Node.TEXT_NODE) {
    const text = (node as Text).data;
    if (text.length > 0) {
      out.push(
        inheritedMarks.length > 0
          ? { type: "text", text, marks: [...inheritedMarks] }
          : { type: "text", text },
      );
    }
    return;
  }
  if (node.nodeType !== Node.ELEMENT_NODE) return;
  const el = node as Element;
  if (isPlaceholderBr(el)) return;
  if (isHardBreakElement(el)) {
    out.push({ type: "hardBreak" });
    return;
  }

  const nextMarks = [...inheritedMarks];
  const tag = el.tagName;
  if (tag === "STRONG" || tag === "B") {
    nextMarks.push({ type: "bold" });
  } else if (tag === "EM" || tag === "I") {
    nextMarks.push({ type: "italic" });
  } else if (tag === "S" || tag === "DEL" || tag === "STRIKE") {
    nextMarks.push({ type: "strike" });
  } else if (tag === "CODE") {
    nextMarks.push({ type: "code" });
  } else if (tag === "A") {
    const href = normalizeRichTextLinkHref(el.getAttribute("href"));
    if (href) nextMarks.push({ type: "link", attrs: { href } });
  }

  for (let child = el.firstChild; child; child = child.nextSibling) {
    collectInlineNodes(child, nextMarks, out);
  }
}
