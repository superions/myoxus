// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Store } from "@virgultum/core/store";
import type * as Y from "yjs";

import type { FindMatch, FindOptions, ReplaceSummary } from "./types";

const INLINE_OBJECT_SENTINEL_KEYS = new Set([
  "reference",
  "documentField",
  "mention",
  "footnote",
  "annotation",
  "latex",
]);

const UNICODE_LETTER = /\p{L}/u;
const WORD_TOKEN = /\p{L}[\p{L}\p{N}_]*/gu;

function capitalizeWord(word: string): string {
  const chars = Array.from(word);
  if (chars.length === 0) return word;
  return (
    (chars[0]?.toUpperCase() ?? "") + chars.slice(1).join("").toLowerCase()
  );
}

function isWordCapitalized(word: string): boolean {
  const chars = Array.from(word);
  const first = chars[0];
  if (!first) return false;
  if (first !== first.toUpperCase() || first === first.toLowerCase()) {
    return false;
  }
  const rest = chars.slice(1).join("");
  return rest === rest.toLowerCase();
}

/**
 * Adapt `replacement` casing to match `matchedText` (ALL UPPER, all lower,
 * multi-word Title Case, or sentence/single-word Capitalized) with Unicode
 * and German casing safety.
 */
export function applyPreserveCase(
  matchedText: string,
  replacement: string,
): string {
  if (!matchedText || !replacement) return replacement;
  if (!UNICODE_LETTER.test(matchedText)) return replacement;

  const upper = matchedText.toUpperCase();
  const lower = matchedText.toLowerCase();

  // ALL UPPER (at least one cased letter)
  if (matchedText === upper && matchedText !== lower) {
    return replacement.toUpperCase();
  }

  // all lower (at least one cased letter)
  if (matchedText === lower && matchedText !== upper) {
    return replacement.toLowerCase();
  }

  const matchedWords = matchedText.match(WORD_TOKEN) ?? [];
  if (matchedWords.length > 1 && matchedWords.every(isWordCapitalized)) {
    return replacement.replace(WORD_TOKEN, (word) => capitalizeWord(word));
  }

  // Single-word or sentence-initial capitalization: first letter upper, rest lower.
  const firstLetterMatch = matchedText.match(UNICODE_LETTER);
  if (firstLetterMatch && firstLetterMatch.index !== undefined) {
    const idx = firstLetterMatch.index;
    const first = firstLetterMatch[0];
    const rest = matchedText.slice(idx + first.length);
    if (
      first === first.toUpperCase() &&
      first !== first.toLowerCase() &&
      rest === rest.toLowerCase()
    ) {
      const firstReplacementLetter = replacement.match(UNICODE_LETTER);
      if (
        !firstReplacementLetter ||
        firstReplacementLetter.index === undefined
      ) {
        return replacement;
      }
      const rIdx = firstReplacementLetter.index;
      const rFirst = firstReplacementLetter[0];
      return (
        replacement.slice(0, rIdx) +
        rFirst.toUpperCase() +
        replacement.slice(rIdx + rFirst.length).toLowerCase()
      );
    }
  }

  return replacement;
}

/**
 * Expand Regex replacement tokens (`$$`, `$&`, `$1`–`$99`) in a single pass
 * so capture-group values containing `$` sequences are never re-expanded.
 */
function expandRegexReplacement(match: FindMatch, replacement: string): string {
  let out = "";
  let i = 0;
  const groups = match.groups ?? [];

  while (i < replacement.length) {
    const ch = replacement[i];
    if (ch !== "$" || i + 1 >= replacement.length) {
      out += ch;
      i += 1;
      continue;
    }

    const next = replacement[i + 1];
    if (next === "$") {
      out += "$";
      i += 2;
      continue;
    }
    if (next === "&") {
      out += match.text;
      i += 2;
      continue;
    }

    if (next && next >= "0" && next <= "9") {
      // Support 2-digit group index when valid, otherwise 1-digit.
      const twoDigit =
        i + 2 < replacement.length &&
        replacement[i + 2]! >= "0" &&
        replacement[i + 2]! <= "9"
          ? Number(replacement.slice(i + 1, i + 3))
          : null;
      if (twoDigit !== null && twoDigit >= 1 && twoDigit <= groups.length) {
        out += groups[twoDigit - 1] ?? "";
        i += 3;
        continue;
      }
      const oneDigit = Number(next);
      if (oneDigit >= 1 && oneDigit <= groups.length) {
        out += groups[oneDigit - 1] ?? "";
        i += 2;
        continue;
      }
      // Preserve literal `$N` when the regex does not define group N (matches JS String.prototype.replace).
    }

    out += "$";
    i += 1;
  }

  return out;
}

export function computeReplacementText(
  match: FindMatch,
  replacement: string,
  options: Pick<FindOptions, "useRegex" | "preserveCase">,
): string {
  if (options.useRegex) {
    return expandRegexReplacement(match, replacement);
  }
  if (options.preserveCase) {
    return applyPreserveCase(match.text, replacement);
  }
  return replacement;
}

type DeltaOp = {
  insert: unknown;
  attributes?: Record<string, unknown>;
};

interface DeltaRunSpan {
  readonly start: number;
  readonly end: number;
  readonly attrs: Record<string, unknown>;
}

function buildDeltaSpans(delta: readonly DeltaOp[]): DeltaRunSpan[] {
  const spans: DeltaRunSpan[] = [];
  let cursor = 0;
  for (const op of delta) {
    const len = typeof op.insert === "string" ? op.insert.length : 1;
    const attrs: Record<string, unknown> = {};
    if (op.attributes) {
      for (const [key, value] of Object.entries(op.attributes)) {
        if (value !== undefined && !INLINE_OBJECT_SENTINEL_KEYS.has(key)) {
          attrs[key] = value;
        }
      }
    }
    spans.push({ start: cursor, end: cursor + len, attrs });
    cursor += len;
  }
  return spans;
}

function attributesAtSpans(
  spans: readonly DeltaRunSpan[],
  offset: number,
): Record<string, unknown> {
  let lo = 0;
  let hi = spans.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const span = spans[mid]!;
    if (offset < span.start) {
      hi = mid - 1;
    } else if (offset >= span.end) {
      lo = mid + 1;
    } else {
      return { ...span.attrs };
    }
  }
  return {};
}

/**
 * Read formatting attributes at `offset` inside a Y.Text, stripping any
 * inline-object sentinel keys. Passing the returned plain object explicitly
 * to `yText.insert` prevents Yjs from inheriting adjacent sentinel attributes
 * (such as `reference` or `mention`) from `offset - 1`.
 */
export function attributesAt(
  yText: Y.Text,
  offset: number,
): Record<string, unknown> {
  const spans = buildDeltaSpans(yText.toDelta() as DeltaOp[]);
  return attributesAtSpans(spans, offset);
}

export interface ReplaceGuard {
  readonly trashed?: boolean;
  readonly capped?: boolean;
}

function applyReplacements(
  store: Store,
  matches: readonly FindMatch[],
  replacement: string,
  options: Pick<FindOptions, "useRegex" | "preserveCase">,
  guard?: ReplaceGuard,
): ReplaceSummary {
  if (matches.length === 0) {
    return {
      replacedCount: 0,
      skippedProtectedCount: 0,
      skippedReadonlyCount: 0,
    };
  }

  if (store.readonly || guard?.trashed) {
    return {
      replacedCount: 0,
      skippedProtectedCount: 0,
      skippedReadonlyCount: matches.length,
    };
  }

  if (guard?.capped) {
    return {
      replacedCount: 0,
      skippedProtectedCount: 0,
      skippedReadonlyCount: 0,
    };
  }

  let skippedProtectedCount = 0;
  const grouped = new Map<string, FindMatch[]>();

  for (const match of matches) {
    if (match.protected) {
      skippedProtectedCount += 1;
      continue;
    }
    const list = grouped.get(match.segment.id);
    if (list) {
      list.push(match);
    } else {
      grouped.set(match.segment.id, [match]);
    }
  }

  if (grouped.size === 0) {
    return {
      replacedCount: 0,
      skippedProtectedCount,
      skippedReadonlyCount: 0,
    };
  }

  let replacedCount = 0;

  // Bracket the entire mutation with captureSync so Replace All reverts
  // atomically in a single Cmd/Ctrl+Z undo step.
  store.captureSync();
  store.transact(() => {
    for (const segMatches of grouped.values()) {
      const first = segMatches[0];
      if (!first) continue;
      const segment = first.segment;

      // Apply in descending offset order so earlier offsets stay valid.
      const sorted = [...segMatches].sort((a, b) => b.start - a.start);

      if (segment.storage === "ytext" && segment.yText) {
        const yText = segment.yText;
        const liveText = yText.toString();
        // Snapshot delta spans once per segment: descending-offset mutations
        // leave all earlier offsets' formatting runs untouched (O(ops + M log ops)).
        const deltaSpans = buildDeltaSpans(yText.toDelta() as DeltaOp[]);
        let lastStart = Number.POSITIVE_INFINITY;

        for (const match of sorted) {
          if (match.end > lastStart) continue;
          const length = match.end - match.start;
          if (length <= 0) continue;
          if (match.end > liveText.length) continue;
          // Refuse to mutate stale offsets if a remote/local edit shifted text
          // during the re-index debounce window.
          if (liveText.slice(match.start, match.end) !== match.text) continue;

          const nextText = computeReplacementText(match, replacement, options);
          const attrs = attributesAtSpans(deltaSpans, match.start);

          // Insert before delete so inline formatting and RelativePosition anchors survive.
          if (nextText.length > 0) {
            yText.insert(match.start, nextText, attrs);
          }
          yText.delete(match.start + nextText.length, length);
          lastStart = match.start;
          replacedCount += 1;
        }
      } else if (segment.storage === "string-prop" && segment.blockId) {
        const block = store.getBlock(segment.blockId);
        if (!block) continue;
        let current = segment.getText();
        let lastStart = Number.POSITIVE_INFINITY;
        let changed = 0;

        for (const match of sorted) {
          if (match.end > lastStart) continue;
          if (match.end > current.length) continue;
          if (current.slice(match.start, match.end) !== match.text) continue;
          const nextText = computeReplacementText(match, replacement, options);
          current =
            current.slice(0, match.start) + nextText + current.slice(match.end);
          lastStart = match.start;
          changed += 1;
        }

        if (changed > 0) {
          store.updateBlock(block.model, {
            [segment.propName ?? "caption"]: current,
          });
          replacedCount += changed;
        }
      }
    }
  });
  store.captureSync();

  return {
    replacedCount,
    skippedProtectedCount,
    skippedReadonlyCount: 0,
  };
}

export function replaceMatch(
  store: Store,
  match: FindMatch,
  replacement: string,
  options: Pick<FindOptions, "useRegex" | "preserveCase">,
  guard?: ReplaceGuard,
): ReplaceSummary {
  return applyReplacements(store, [match], replacement, options, guard);
}

export function replaceAllMatches(
  store: Store,
  matches: readonly FindMatch[],
  replacement: string,
  options: Pick<FindOptions, "useRegex" | "preserveCase">,
  guard?: ReplaceGuard,
): ReplaceSummary {
  return applyReplacements(store, matches, replacement, options, guard);
}
