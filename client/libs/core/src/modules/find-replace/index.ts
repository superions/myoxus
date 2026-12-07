// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

export {
  buildMatchSnippetPage,
  collectSearchableSegments,
  extractMatchSnippet,
  extractSearchableRuns,
  findMatchesInStore,
  type SearchableTextRun,
} from "./engine";
export {
  evaluateSearchHandoff,
  normalizeSearchHandoffQuery,
  type SearchHandoffEvaluation,
  stripFindParamFromSearch,
} from "./handoff";
export {
  applyPreserveCase,
  attributesAt,
  computeReplacementText,
  replaceAllMatches,
  replaceMatch,
  type ReplaceGuard,
} from "./replace";
export {
  type FindFocusRequest,
  FindReplaceService,
  type SelectionScopeProvider,
} from "./session";
export {
  captureSingleLineSelection,
  createDocumentFindHotkeyListener,
  openDocumentFind,
  shouldIgnoreFindHotkey,
} from "./shortcuts";
export {
  DEFAULT_FIND_OPTIONS,
  FIND_SNIPPET_PAGE_SIZE,
  type FindCellKey,
  type FindGroupKind,
  type FindMatch,
  type FindMatchSnippet,
  type FindMatchSnippetGroup,
  type FindMatchSnippetItem,
  type FindMatchSnippetOptions,
  type FindMatchSnippetPage,
  type FindMode,
  type FindOptions,
  type FindPageTextRange,
  type FindResult,
  type FindSegment,
  type FindSegmentGroup,
  type FindSegmentModeScope,
  type FindSelectionScope,
  type FindStorageKind,
  type FindTargetKind,
  MAX_FIND_MATCHES,
  type ReplaceSummary,
} from "./types";
