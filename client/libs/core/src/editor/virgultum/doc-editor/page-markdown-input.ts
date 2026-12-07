// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DeltaInsert } from "@virgultum/core/store";
import { isValidUrl, normalizeUrl } from "@virgultum/core/utils/url";

export const OBSIDIAN_HIGHLIGHT_BACKGROUND =
  "var(--myoxus-text-highlight-yellow)";

export interface CalloutPrefixMatch {
  readonly kind: string;
  readonly foldable: boolean;
  readonly defaultOpen: boolean;
  readonly title: string;
}

/**
 * Recognizes Obsidian callout headers typed live in a quote or plain paragraph:
 * - In quote: `[!note]`, `[!tip]+`, `[!warning]-`, `[!info]+ Custom title`
 * - In plain text: `> [!note]`, `> [!tip]+`, `> [!warning]-`, `> [!info]+ Custom title`
 *
 * When `allowTitle` is false (Space trigger), only bare headers without title match
 * so users can continue typing a custom title before pressing Enter.
 */
export function matchObsidianCalloutPrefix(
  prefix: string,
  lineKind: string,
  allowTitle: boolean,
): CalloutPrefixMatch | null {
  if (lineKind !== "quote" && lineKind !== "text") return null;
  const source =
    lineKind === "text"
      ? prefix.startsWith(">")
        ? prefix.slice(1).trimStart()
        : null
      : prefix;
  if (source === null) return null;

  const pattern = allowTitle
    ? /^\[!([a-zA-Z][a-zA-Z0-9_-]*)\]([+-])?(?:\s+(.*))?$/
    : /^\[!([a-zA-Z][a-zA-Z0-9_-]*)\]([+-])?$/;
  const match = pattern.exec(source);
  if (!match) return null;

  const kind = match[1].toLowerCase();
  const foldSign = match[2];
  const title = (match[3] ?? "").trim();
  return {
    kind,
    foldable: Boolean(foldSign),
    defaultOpen: foldSign !== "-",
    title,
  };
}

export type InlineMarkdownMatch =
  | {
      readonly kind: "format";
      readonly from: number;
      readonly to: number;
      readonly text: string;
      readonly attributes: Record<string, unknown>;
    }
  | {
      readonly kind: "latex";
      readonly from: number;
      readonly to: number;
      readonly latex: string;
    };

function hasProtectedInlineAttribute(
  attrs: Record<string, unknown> | undefined,
): boolean {
  if (!attrs) return false;
  return Boolean(
    attrs.code ||
    attrs.link ||
    attrs.reference ||
    attrs.mention ||
    attrs.footnote ||
    attrs.annotation ||
    attrs.documentField ||
    typeof attrs.latex === "string",
  );
}

/**
 * Computes the plain-text suffix immediately preceding `caretOffset` that does
 * not cross any protected inline object (code, link, math, reference, etc.).
 */
function plainSegmentBeforeCaret(
  delta: readonly DeltaInsert[],
  caretOffset: number,
): { baseOffset: number; text: string } | null {
  let cursor = 0;
  let eligibleStart = 0;
  let fullText = "";

  for (const op of delta) {
    if (typeof op.insert !== "string") continue;
    const len = op.insert.length;
    const nextCursor = cursor + len;
    const attrs = op.attributes as Record<string, unknown> | undefined;

    if (cursor >= caretOffset) break;

    const sliceLen = Math.min(len, caretOffset - cursor);
    if (hasProtectedInlineAttribute(attrs)) {
      eligibleStart = cursor + sliceLen;
      fullText += op.insert.slice(0, sliceLen);
    } else {
      fullText += op.insert.slice(0, sliceLen);
    }
    cursor = nextCursor;
  }

  if (eligibleStart >= caretOffset) return null;
  return {
    baseOffset: eligibleStart,
    text: fullText.slice(eligibleStart, caretOffset),
  };
}

function isLikelyCurrencyAmount(inner: string): boolean {
  // Reject bare numeric/currency expressions like `$5`, `$12.99`, `$1,000`
  return /^\d[\d.,\s]*$/.test(inner);
}

/**
 * Matches live Markdown inline formatting right before the user presses Space.
 * Designed for high precision: never mangles snake_case identifiers, currency
 * amounts like `$5 and $10`, or existing inline code / links / references.
 */
export function matchInlineMarkdownBeforeSpace(
  delta: readonly DeltaInsert[],
  caretOffset: number,
): InlineMarkdownMatch | null {
  const segment = plainSegmentBeforeCaret(delta, caretOffset);
  if (!segment || segment.text.length < 3) return null;

  const { baseOffset, text } = segment;

  // 1. Inline display-delimited math `$$formula$$`
  const doubleLatex = /\$\$([^\s$](?:[^$]*[^\s$])?)\$\$$/.exec(text);
  if (doubleLatex && doubleLatex[1]) {
    const start = doubleLatex.index;
    return {
      kind: "latex",
      from: baseOffset + start,
      to: caretOffset,
      latex: doubleLatex[1],
    };
  }

  // 2. Single-dollar inline math `$formula$` (currency-safe)
  const singleLatex = /(?:^|([^\w$\\]))\$([^\s$](?:[^$\n]*[^\s$])?)\$$/.exec(
    text,
  );
  if (
    singleLatex &&
    singleLatex[2] &&
    !isLikelyCurrencyAmount(singleLatex[2])
  ) {
    const leadLen = singleLatex[1]?.length ?? 0;
    const start = singleLatex.index + leadLen;
    // Reject if immediately preceded by another `$`
    if (start === 0 || text[start - 1] !== "$") {
      return {
        kind: "latex",
        from: baseOffset + start,
        to: caretOffset,
        latex: singleLatex[2],
      };
    }
  }

  // 3. Inline Markdown link `[label](url)`
  const linkMatch = /\[([^\]\n]+)\]\(([^)\s]+)\)$/.exec(text);
  if (linkMatch && linkMatch[1] && linkMatch[2] && isValidUrl(linkMatch[2])) {
    // Do not match image syntax `![alt](url)`
    const start = linkMatch.index;
    if (start === 0 || text[start - 1] !== "!") {
      return {
        kind: "format",
        from: baseOffset + start,
        to: caretOffset,
        text: linkMatch[1],
        attributes: { link: normalizeUrl(linkMatch[2]) },
      };
    }
  }

  // 4. Inline code `` `code` ``
  const codeMatch = /`([^\s`](?:[^`]*[^\s`])?|[^\s`])`$/.exec(text);
  if (codeMatch && codeMatch[1]) {
    const start = codeMatch.index;
    if (start === 0 || text[start - 1] !== "`") {
      return {
        kind: "format",
        from: baseOffset + start,
        to: caretOffset,
        text: codeMatch[1],
        attributes: { code: true },
      };
    }
  }

  // 5. Highlight `==text==` (Obsidian native highlight)
  const highlightMatch = /==([^\s=](?:[^=]*[^\s=])?|[^\s=])==$/.exec(text);
  if (highlightMatch && highlightMatch[1]) {
    return {
      kind: "format",
      from: baseOffset + highlightMatch.index,
      to: caretOffset,
      text: highlightMatch[1],
      attributes: { background: OBSIDIAN_HIGHLIGHT_BACKGROUND },
    };
  }

  // 6. Strikethrough `~~text~~`
  const strikeMatch = /~~([^\s~](?:[^~]*[^\s~])?|[^\s~])~~$/.exec(text);
  if (strikeMatch && strikeMatch[1]) {
    return {
      kind: "format",
      from: baseOffset + strikeMatch.index,
      to: caretOffset,
      text: strikeMatch[1],
      attributes: { strike: true },
    };
  }

  // 7. Bold + Italic `***text***`
  const boldItalicMatch = /\*\*\*([^\s*](?:[^*]*[^\s*])?|[^\s*])\*\*\*$/.exec(
    text,
  );
  if (boldItalicMatch && boldItalicMatch[1]) {
    return {
      kind: "format",
      from: baseOffset + boldItalicMatch.index,
      to: caretOffset,
      text: boldItalicMatch[1],
      attributes: { bold: true, italic: true },
    };
  }

  // 8. Bold `**text**` or `__text__` (underscore guarded by boundary)
  const boldStarMatch = /\*\*([^\s*](?:[^*]*[^\s*])?|[^\s*])\*\*$/.exec(text);
  if (boldStarMatch && boldStarMatch[1]) {
    const start = boldStarMatch.index;
    if (start === 0 || text[start - 1] !== "*") {
      return {
        kind: "format",
        from: baseOffset + start,
        to: caretOffset,
        text: boldStarMatch[1],
        attributes: { bold: true },
      };
    }
  }
  const boldUnderMatch = /(?:^|(\s))__([^\s_](?:[^_]*[^\s_])?|[^\s_])__$/.exec(
    text,
  );
  if (boldUnderMatch && boldUnderMatch[2]) {
    const leadLen = boldUnderMatch[1]?.length ?? 0;
    return {
      kind: "format",
      from: baseOffset + boldUnderMatch.index + leadLen,
      to: caretOffset,
      text: boldUnderMatch[2],
      attributes: { bold: true },
    };
  }

  // 9. Italic `*text*` or `_text_` (word-boundary safe for `_`)
  const italicStarMatch = /\*([^\s*](?:[^*]*[^\s*])?|[^\s*])\*$/.exec(text);
  if (italicStarMatch && italicStarMatch[1]) {
    const start = italicStarMatch.index;
    if (start === 0 || text[start - 1] !== "*") {
      return {
        kind: "format",
        from: baseOffset + start,
        to: caretOffset,
        text: italicStarMatch[1],
        attributes: { italic: true },
      };
    }
  }
  const italicUnderMatch = /(?:^|(\s))_([^\s_](?:[^_]*[^\s_])?|[^\s_])_$/.exec(
    text,
  );
  if (italicUnderMatch && italicUnderMatch[2]) {
    const leadLen = italicUnderMatch[1]?.length ?? 0;
    return {
      kind: "format",
      from: baseOffset + italicUnderMatch.index + leadLen,
      to: caretOffset,
      text: italicUnderMatch[2],
      attributes: { italic: true },
    };
  }

  return null;
}
