// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Store } from "@virgultum/core/store";

import { findMatchesInStore } from "./engine";
import { DEFAULT_FIND_OPTIONS, type FindMode } from "./types";

/**
 * Normalize a workspace search query for document Find & Replace handoff:
 * trims whitespace, strips negated `-excluded` / `-"excluded"` clauses,
 * removes standalone boolean `OR`/`AND` operators, and unwraps quoted phrases
 * while keeping the literal search phrase intact.
 */
export function normalizeSearchHandoffQuery(rawQuery: string): string {
  const trimmed = rawQuery.trim();
  if (!trimmed) return "";

  // Drop negated phrases (-"foo bar") and negated tokens (-foo).
  let cleaned = trimmed.replace(/(?:^|\s)-"[^"]*"/g, " ");
  cleaned = cleaned.replace(/(?:^|\s)-\S+/g, " ");

  // Remove standalone uppercase boolean operators OR / AND.
  cleaned = cleaned.replace(/(?:^|\s)(?:OR|AND)(?=\s|$)/g, " ");

  // Unwrap surrounding quotes around phrases.
  cleaned = cleaned.replace(/"([^"]*)"/g, "$1");

  return cleaned.replace(/\s+/g, " ").trim();
}

/**
 * Remove only the transient `find` query parameter from a URL search string,
 * preserving `mode`, `blockIds`, and all other parameters verbatim.
 */
export function stripFindParamFromSearch(search: string): string {
  const params = new URLSearchParams(search);
  if (!params.has("find")) return search;
  params.delete("find");
  const serialized = params.toString();
  return serialized ? `?${serialized}` : "";
}

export interface SearchHandoffEvaluation {
  readonly hasActiveBodyMatch: boolean;
  readonly hasOtherModeBodyMatch: boolean;
  readonly shouldOpen: boolean;
}

/**
 * Evaluate whether a search-result handoff query matches live document body
 * content in either the active mode or the opposite mode (never title-only).
 */
export function evaluateSearchHandoff(
  store: Store,
  query: string,
  context: {
    readonly mode: FindMode;
    readonly isJournal?: boolean;
  },
): SearchHandoffEvaluation {
  if (!query) {
    return {
      hasActiveBodyMatch: false,
      hasOtherModeBodyMatch: false,
      shouldOpen: false,
    };
  }
  const result = findMatchesInStore(store, query, DEFAULT_FIND_OPTIONS, {
    mode: context.mode,
    isJournal: context.isJournal,
  });
  const hasActiveBodyMatch = result.matches.some((match) => !match.isTitle);
  const hasOtherModeBodyMatch = result.otherModeHasBodyMatch;
  return {
    hasActiveBodyMatch,
    hasOtherModeBodyMatch,
    shouldOpen: hasActiveBodyMatch || hasOtherModeBodyMatch,
  };
}
