function escapeRegExp(input: string) {
  return input.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/**
 * Checks if the name is a fuzzy match of the query.
 * If matchInitial = true, the first char must match as well.
 */
export function fuzzyMatch(
  name: string,
  query: string,
  matchInitial?: boolean,
) {
  const pureName = [...name.trim().toLowerCase()]
    .filter((char) => char !== " ")
    .join("");

  const regex = new RegExp(
    [...query]
      .filter((char) => char !== " ")
      .map((item) => `${escapeRegExp(item)}.*`)
      .join(""),
    "i",
  );

  if (matchInitial && query.length > 0 && !pureName.startsWith(query[0])) {
    return false;
  }

  return regex.test(pureName);
}

export interface FuzzyMatchResult {
  readonly matched: boolean;
  readonly score: number;
  /** Half-open [start, end) character index ranges in the original text. */
  readonly ranges: readonly (readonly [number, number])[];
}

function isWordBoundary(text: string, index: number): boolean {
  if (index <= 0) return true;
  const prev = text[index - 1];
  return /[\s\-_/.,:;()[\]{}|#]/.test(prev);
}

/** Merge contiguous or overlapping half-open ranges into minimal spans. */
function mergeRanges(
  indices: readonly number[],
): (readonly [number, number])[] {
  if (indices.length === 0) return [];
  const spans: [number, number][] = [];
  for (const idx of indices) {
    const last = spans.at(-1);
    if (last && last[1] === idx) {
      last[1] = idx + 1;
    } else {
      spans.push([idx, idx + 1]);
    }
  }
  return spans;
}

/**
 * Case-insensitive scorer combining exact, prefix, word-boundary substring,
 * multi-token AND substring, and fuzzy subsequence matching.
 *
 * Scoring tiers (higher is better):
 * - Exact match: ~1000+
 * - Prefix match: ~800+
 * - Word-boundary substring: ~650+
 * - Contiguous substring: ~500+
 * - Multi-token AND substring: ~400+
 * - Fuzzy subsequence (e.g. "mxsux" -> "Myoxus UX"): ~100..380
 */
export function fuzzyMatchText(
  text: string,
  rawQuery: string,
): FuzzyMatchResult {
  const query = rawQuery.trim();
  if (!query) {
    return { matched: true, score: 0, ranges: [] };
  }
  if (!text) {
    return { matched: false, score: 0, ranges: [] };
  }

  const lowerText = text.toLocaleLowerCase();
  const lowerQuery = query.toLocaleLowerCase();

  // 1. Contiguous substring (includes exact & prefix)
  const directIndex = lowerText.indexOf(lowerQuery);
  if (directIndex !== -1) {
    const exact = directIndex === 0 && lowerText.length === lowerQuery.length;
    const prefix = directIndex === 0;
    const boundary = isWordBoundary(text, directIndex);
    const lengthPenalty = Math.min(
      80,
      Math.max(0, text.length - query.length) * 0.5,
    );
    const base = exact ? 1000 : prefix ? 820 : boundary ? 680 : 540;
    return {
      matched: true,
      score: Math.round(base - lengthPenalty - directIndex * 0.5),
      ranges: [[directIndex, directIndex + lowerQuery.length]],
    };
  }

  // 2. Multi-token AND match (space-separated tokens each matching substring or subsequence)
  const tokens = lowerQuery.split(/\s+/).filter(Boolean);
  if (tokens.length > 1) {
    const allIndices: number[] = [];
    let totalScore = 0;
    let allMatched = true;
    for (const token of tokens) {
      const idx = lowerText.indexOf(token);
      if (idx !== -1) {
        for (let i = idx; i < idx + token.length; i++) allIndices.push(i);
        totalScore += isWordBoundary(text, idx) ? 140 : 100;
      } else {
        const sub = matchSubsequence(text, lowerText, token);
        if (!sub) {
          allMatched = false;
          break;
        }
        allIndices.push(...sub.indices);
        totalScore += Math.max(20, Math.round(sub.score * 0.3));
      }
    }
    if (allMatched) {
      const uniqueSorted = [...new Set(allIndices)].sort((a, b) => a - b);
      const lengthPenalty = Math.min(60, text.length * 0.3);
      return {
        matched: true,
        score: Math.max(
          50,
          Math.round(320 + totalScore / tokens.length - lengthPenalty),
        ),
        ranges: mergeRanges(uniqueSorted),
      };
    }
    return { matched: false, score: 0, ranges: [] };
  }

  // 3. Single-token fuzzy subsequence (requires >= 2 chars to avoid single-char noise)
  if (lowerQuery.length < 2) {
    return { matched: false, score: 0, ranges: [] };
  }
  const sub = matchSubsequence(text, lowerText, lowerQuery);
  if (!sub) {
    return { matched: false, score: 0, ranges: [] };
  }
  return {
    matched: true,
    score: sub.score,
    ranges: mergeRanges(sub.indices),
  };
}

function matchSubsequence(
  original: string,
  lowerText: string,
  lowerQuery: string,
): { score: number; indices: number[] } | null {
  const qLen = lowerQuery.length;
  const tLen = lowerText.length;
  if (qLen === 0 || qLen > tLen) return null;

  // Greedy lookahead preferring word-boundary / camelCase starts over arbitrary inner letters.
  const indices: number[] = [];
  let cursor = 0;
  for (let qi = 0; qi < qLen; qi++) {
    const ch = lowerQuery[qi];
    let chosen = -1;
    let firstHit = -1;
    for (let ti = cursor; ti < tLen; ti++) {
      if (lowerText[ti] !== ch) continue;
      if (firstHit === -1) firstHit = ti;
      const boundary =
        isWordBoundary(original, ti) ||
        (ti > 0 &&
          original[ti] !== lowerText[ti] &&
          original[ti - 1] === lowerText[ti - 1]);
      if (
        boundary ||
        (indices.length > 0 && ti === indices[indices.length - 1] + 1)
      ) {
        chosen = ti;
        break;
      }
    }
    if (chosen === -1) chosen = firstHit;
    if (chosen === -1) return null;
    indices.push(chosen);
    cursor = chosen + 1;
  }

  // Score by consecutive runs, word-boundary hits, and compactness.
  let consecutiveBonus = 0;
  let boundaryBonus = 0;
  for (let i = 0; i < indices.length; i++) {
    const idx = indices[i];
    if (i > 0 && idx === indices[i - 1] + 1) consecutiveBonus += 24;
    if (isWordBoundary(original, idx)) boundaryBonus += 32;
    else if (
      idx > 0 &&
      original[idx] !== lowerText[idx] &&
      original[idx - 1] === lowerText[idx - 1]
    ) {
      boundaryBonus += 20;
    }
  }
  const span = indices[indices.length - 1] - indices[0] + 1;
  const compactness = Math.round((qLen / Math.max(1, span)) * 120);
  const startPenalty = Math.min(40, indices[0] * 1.5);
  const score = Math.max(
    40,
    Math.min(
      390,
      Math.round(
        100 + consecutiveBonus + boundaryBonus + compactness - startPenalty,
      ),
    ),
  );
  return { score, indices };
}

/** Wrap matched ranges with `\uE000` / `\uE001` markers used by QuickSearch / AtMenu highlighters. */
export function markFuzzyRanges(
  text: string,
  ranges: readonly (readonly [number, number])[],
): string {
  if (ranges.length === 0) return text;
  let result = "";
  let cursor = 0;
  for (const [start, end] of ranges) {
    if (start < cursor) continue;
    result +=
      text.slice(cursor, start) + "\uE000" + text.slice(start, end) + "\uE001";
    cursor = end;
  }
  return result + text.slice(cursor);
}
