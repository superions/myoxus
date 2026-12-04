// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

export {
  collectSearchableSegments,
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
  type FindCellKey,
  type FindMatch,
  type FindMode,
  type FindOptions,
  type FindPageTextRange,
  type FindResult,
  type FindSegment,
  type FindSegmentModeScope,
  type FindSelectionScope,
  type FindStorageKind,
  type FindTargetKind,
  MAX_FIND_MATCHES,
  type ReplaceSummary,
} from "./types";
