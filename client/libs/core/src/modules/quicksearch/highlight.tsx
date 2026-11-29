// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { ColorSwatch, Highlight, Mark } from "@myoxus/ui-facade";
import { Fragment } from "react";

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

/** Ranks a candidate label by phrase/word match and annotates hits with `<b>`. */
export function matchQuickSearchText(
  candidate: string,
  rawQuery: string,
): TextMatchResult {
  const query = rawQuery.trim();
  if (!query) return { matched: true, score: 0, markedText: candidate };
  const lowerCandidate = candidate.toLocaleLowerCase();
  const lowerQuery = query.toLocaleLowerCase();
  const exactIndex = lowerCandidate.indexOf(lowerQuery);
  if (exactIndex !== -1) {
    const end = exactIndex + lowerQuery.length;
    return {
      matched: true,
      score: (exactIndex === 0 ? 120 : 80) - Math.min(exactIndex, 40),
      markedText: `${candidate.slice(0, exactIndex)}<b>${candidate.slice(exactIndex, end)}</b>${candidate.slice(end)}`,
    };
  }
  const tokens = lowerQuery.split(/\s+/).filter(Boolean);
  if (tokens.length <= 1)
    return { matched: false, score: 0, markedText: candidate };
  const spans: Array<[number, number]> = [];
  for (const token of tokens) {
    const idx = lowerCandidate.indexOf(token);
    if (idx === -1) return { matched: false, score: 0, markedText: candidate };
    spans.push([idx, idx + token.length]);
  }
  spans.sort((a, b) => a[0] - b[0]);
  const merged: Array<[number, number]> = [];
  for (const [start, end] of spans) {
    const prev = merged.at(-1);
    if (prev && start <= prev[1]) prev[1] = Math.max(prev[1], end);
    else merged.push([start, end]);
  }
  let markedText = "";
  let pos = 0;
  for (const [start, end] of merged) {
    markedText += `${candidate.slice(pos, start)}<b>${candidate.slice(start, end)}</b>`;
    pos = end;
  }
  return {
    matched: true,
    score: 50,
    markedText: markedText + candidate.slice(pos),
  };
}

/** Projects `<b>...</b>` snippets onto `<Mark>` and plain strings onto `<Highlight>`. */
export function HighlightText({
  text,
  start = "<b>",
  end = "</b>",
  highlight,
}: HighlightTextProps) {
  if (!text) return null;
  if (start && end && text.includes(start)) {
    return (
      <>
        {tokenizeHighlightedMarkup(text, start, end).map((seg, idx) =>
          seg.marked ? (
            <Mark key={idx} color="myoxus">
              {seg.text}
            </Mark>
          ) : (
            <Fragment key={idx}>{seg.text}</Fragment>
          ),
        )}
      </>
    );
  }
  if (highlight)
    return (
      <Highlight component="span" color="myoxus" highlight={highlight}>
        {text}
      </Highlight>
    );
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
