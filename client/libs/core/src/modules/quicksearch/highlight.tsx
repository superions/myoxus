// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { ColorSwatch, Highlight, Mark } from "@myoxus/ui-facade";
import { Fragment } from "react";

import { fuzzyMatchText } from "../../utils/fuzzy-match";
import { isWorkspaceTagColorRole } from "../tag/color-role";

export interface HighlightSegment {
  readonly text: string;
  readonly marked: boolean;
}

export interface TextMatchResult {
  readonly matched: boolean;
  readonly score: number;
  readonly markedText: string;
}

export interface HighlightTextProps {
  readonly text: string;
  readonly start?: string;
  readonly end?: string;
  readonly highlight?: string | string[];
  readonly maxLength?: number;
  readonly maxPrefix?: number;
  readonly truncate?: boolean;
}

function mergeMatchRanges(
  ranges: readonly (readonly [number, number])[],
): Array<[number, number]> {
  if (ranges.length === 0) return [];
  const sorted = ranges
    .map(([start, end]): [number, number] => [start, end])
    .sort((a, b) => a[0] - b[0]);
  const merged: Array<[number, number]> = [sorted[0]];
  for (let i = 1; i < sorted.length; i++) {
    const prev = merged[merged.length - 1];
    const [start, end] = sorted[i];
    if (start <= prev[1]) {
      prev[1] = Math.max(prev[1], end);
    } else {
      merged.push([start, end]);
    }
  }
  return merged;
}

/**
 * Formats match spans with `before`/`after` tags while applying bounded
 * prefix/suffix truncation so long snippets keep the matched substring visible.
 */
export function formatHighlightedMatches(
  originText: string,
  before: string,
  after: string,
  matches: readonly (readonly [number, number])[],
  {
    maxLength = 50,
    maxPrefix = 20,
  }: { readonly maxLength?: number; readonly maxPrefix?: number } = {},
): string | null {
  if (!originText) return null;
  const merged = mergeMatchRanges(matches);
  if (merged.length === 0) return null;

  const firstMatch = merged[0][0];
  const start = Math.max(
    0,
    Math.min(firstMatch - maxPrefix, originText.length - maxLength),
  );
  const end = Math.min(start + maxLength, originText.length);
  const slice = originText.substring(start, end);

  let result = "";
  let pointer = 0;
  for (const [rawStart, rawEnd] of merged) {
    const matchStart = Math.max(0, rawStart - start);
    const matchEnd = Math.min(slice.length, rawEnd - start);
    if (matchStart >= slice.length) break;
    if (matchEnd <= matchStart) continue;
    result += slice.substring(pointer, matchStart);
    result += `${before}${slice.substring(matchStart, matchEnd)}${after}`;
    pointer = matchEnd;
  }
  result += slice.substring(pointer);

  if (start > 0) result = `...${result}`;
  if (end < originText.length) result = `${result}...`;
  return result;
}

/** Splits server/indexer `<b>...</b>` markup into plain and marked segments. */
export function tokenizeHighlightedMarkup(
  source: string,
  openTag = "<b>",
  closeTag = "</b>",
): HighlightSegment[] {
  if (!source) return [];
  if (!openTag || !closeTag || !source.includes(openTag)) {
    return [{ text: source, marked: false }];
  }
  const segments: HighlightSegment[] = [];
  let cursor = 0;
  while (cursor < source.length) {
    const startIdx = source.indexOf(openTag, cursor);
    if (startIdx === -1) {
      segments.push({ text: source.slice(cursor), marked: false });
      break;
    }
    if (startIdx > cursor)
      segments.push({ text: source.slice(cursor, startIdx), marked: false });
    const innerStart = startIdx + openTag.length;
    const endIdx = source.indexOf(closeTag, innerStart);
    if (endIdx === -1) {
      if (innerStart < source.length)
        segments.push({ text: source.slice(innerStart), marked: false });
      break;
    }
    if (endIdx > innerStart)
      segments.push({ text: source.slice(innerStart, endIdx), marked: true });
    cursor = endIdx + closeTag.length;
  }
  return segments;
}

function isHighlightWordBoundary(text: string, index: number): boolean {
  if (index <= 0) return true;
  const prev = text[index - 1];
  if (/[\s\-_/.,:;()[\]{}|#·–—•„“"']/u.test(prev)) return true;
  const curr = text[index];
  const currIsUpper =
    curr !== curr.toLocaleLowerCase() && curr === curr.toLocaleUpperCase();
  if (!currIsUpper) return false;
  if (prev === prev.toLocaleLowerCase()) return true;
  const next = text[index + 1];
  return Boolean(
    next &&
    next === next.toLocaleLowerCase() &&
    next !== next.toLocaleUpperCase(),
  );
}

/**
 * Accepts a fuzzy subsequence only when every merged highlight span begins on a
 * word or camelCase boundary (e.g. "man" -> "Myoxus Architecture Notes"), so
 * unrelated titles do not get scattered single-character highlights.
 */
function isCleanWordBoundaryFuzzyMatch(
  text: string,
  ranges: readonly (readonly [number, number])[],
): boolean {
  if (ranges.length === 0) return false;
  return ranges.every(([start]) => isHighlightWordBoundary(text, start));
}

function isCleanQuickSearchMatch(
  candidate: string,
  query: string,
  mergedRanges: readonly (readonly [number, number])[],
): boolean {
  const lowerCandidate = candidate.toLocaleLowerCase();
  const lowerQuery = query.toLocaleLowerCase();
  if (lowerCandidate.includes(lowerQuery)) {
    return true;
  }
  const tokens = lowerQuery.split(/\s+/u).filter(Boolean);
  if (tokens.length > 1) {
    return tokens.every((token) => {
      if (lowerCandidate.includes(token)) return true;
      const tokenResult = fuzzyMatchText(candidate, token);
      return (
        tokenResult.matched &&
        isCleanWordBoundaryFuzzyMatch(
          candidate,
          mergeMatchRanges(tokenResult.ranges),
        )
      );
    });
  }
  return isCleanWordBoundaryFuzzyMatch(candidate, mergedRanges);
}

/** Ranks a candidate label by exact, prefix, multi-token, or clean word-boundary fuzzy match and annotates hits with `<b>`. */
export function matchQuickSearchText(
  candidate: string,
  rawQuery: string,
  options?: { readonly maxLength?: number; readonly maxPrefix?: number },
): TextMatchResult {
  const query = rawQuery.trim();
  if (!query) return { matched: true, score: 0, markedText: candidate };
  const result = fuzzyMatchText(candidate, query);
  if (!result.matched) {
    return { matched: false, score: 0, markedText: candidate };
  }
  const merged = mergeMatchRanges(result.ranges);
  if (!isCleanQuickSearchMatch(candidate, query, merged)) {
    return { matched: false, score: 0, markedText: candidate };
  }
  const markedText =
    options || candidate.length > 50
      ? (formatHighlightedMatches(candidate, "<b>", "</b>", merged, options) ??
        candidate)
      : (() => {
          let out = "";
          let pos = 0;
          for (const [start, end] of merged) {
            out += `${candidate.slice(pos, start)}<b>${candidate.slice(start, end)}</b>`;
            pos = end;
          }
          return out + candidate.slice(pos);
        })();
  return {
    matched: true,
    score: result.score,
    markedText,
  };
}

function extractHighlightTerms(highlight?: string | string[]): string[] {
  const rawTerms = (Array.isArray(highlight) ? highlight : [highlight ?? ""])
    .flatMap((entry) => {
      const trimmed = entry.trim();
      if (!trimmed) return [];
      const tokens = trimmed
        .split(/\s+/u)
        .map((token) => token.replace(/^"+|"+$/gu, ""))
        .filter(
          (token) =>
            token.length > 0 &&
            token !== "OR" &&
            !(token.startsWith("-") && token.length > 1),
        );
      return tokens.length > 1 ? [trimmed, ...tokens] : tokens;
    })
    .filter(Boolean);
  const seen = new Set<string>();
  const unique: string[] = [];
  for (const term of rawTerms) {
    const key = term.toLocaleLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    unique.push(term);
  }
  return unique;
}

function findAllMatchRanges(
  text: string,
  terms: readonly string[],
): Array<[number, number]> {
  if (!text || terms.length === 0) return [];
  const lowerText = text.toLocaleLowerCase();
  const ranges: Array<[number, number]> = [];
  for (const term of terms) {
    const lowerTerm = term.toLocaleLowerCase();
    if (!lowerTerm) continue;
    let searchFrom = 0;
    while (searchFrom < lowerText.length) {
      const idx = lowerText.indexOf(lowerTerm, searchFrom);
      if (idx === -1) break;
      ranges.push([idx, idx + lowerTerm.length]);
      searchFrom = idx + lowerTerm.length;
    }
  }
  return mergeMatchRanges(ranges);
}

function renderMarkedRanges(
  text: string,
  ranges: readonly (readonly [number, number])[],
) {
  const segments: HighlightSegment[] = [];
  let cursor = 0;
  for (const [start, end] of ranges) {
    if (start > cursor) {
      segments.push({ text: text.slice(cursor, start), marked: false });
    }
    if (end > start) {
      segments.push({ text: text.slice(start, end), marked: true });
    }
    cursor = Math.max(cursor, end);
  }
  if (cursor < text.length) {
    segments.push({ text: text.slice(cursor), marked: false });
  }
  return segments;
}

/** Projects `<b>...</b>` snippets onto `<Mark>` and plain strings onto `<Mark>`/`<Highlight>`. */
export function HighlightText({
  text,
  start = "<b>",
  end = "</b>",
  highlight,
  maxLength = 50,
  maxPrefix = 20,
  truncate = true,
}: HighlightTextProps) {
  if (!text) return null;
  if (start && end && text.includes(start)) {
    return (
      <>
        {tokenizeHighlightedMarkup(text, start, end).map((seg, idx) =>
          seg.marked ? (
            <Mark key={idx} color="myoxus" fw={600}>
              {seg.text}
            </Mark>
          ) : (
            <Fragment key={idx}>{seg.text}</Fragment>
          ),
        )}
      </>
    );
  }
  const terms = extractHighlightTerms(highlight);
  if (terms.length > 0) {
    const directRanges = findAllMatchRanges(text, terms);
    const fuzzyFallback =
      directRanges.length === 0 && terms.length === 1
        ? fuzzyMatchText(text, terms[0] ?? "")
        : null;
    const fuzzyRanges = fuzzyFallback?.matched
      ? mergeMatchRanges(fuzzyFallback.ranges)
      : [];
    const ranges =
      directRanges.length > 0
        ? directRanges
        : isCleanWordBoundaryFuzzyMatch(text, fuzzyRanges)
          ? fuzzyRanges
          : [];
    if (ranges.length > 0) {
      if (truncate) {
        const formatted = formatHighlightedMatches(
          text,
          "<b>",
          "</b>",
          ranges,
          {
            maxLength,
            maxPrefix,
          },
        );
        if (formatted && formatted.includes("<b>")) {
          return (
            <>
              {tokenizeHighlightedMarkup(formatted, "<b>", "</b>").map(
                (seg, idx) =>
                  seg.marked ? (
                    <Mark key={idx} color="myoxus" fw={600}>
                      {seg.text}
                    </Mark>
                  ) : (
                    <Fragment key={idx}>{seg.text}</Fragment>
                  ),
              )}
            </>
          );
        }
      } else {
        return (
          <>
            {renderMarkedRanges(text, ranges).map((seg, idx) =>
              seg.marked ? (
                <Mark key={idx} color="myoxus" fw={600}>
                  {seg.text}
                </Mark>
              ) : (
                <Fragment key={idx}>{seg.text}</Fragment>
              ),
            )}
          </>
        );
      }
    }
    return (
      <Highlight component="span" color="myoxus" highlight={terms}>
        {text}
      </Highlight>
    );
  }
  return text;
}

export function QuickSearchTagIcon({ color }: { readonly color: string }) {
  return isWorkspaceTagColorRole(color) ? (
    <ColorSwatch
      tagColorRole={color}
      shape="circle"
      size="var(--mantine-spacing-xs)"
    />
  ) : (
    <ColorSwatch
      color={color}
      shape="circle"
      size="var(--mantine-spacing-xs)"
    />
  );
}
