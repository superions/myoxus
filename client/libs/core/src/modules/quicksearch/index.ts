// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

export type {
  QuickSearchGroup,
  QuickSearchGroupSection,
  QuickSearchItem,
  QuickSearchItemLabel,
  QuickSearchOptions,
  QuickSearchResultCallback,
  QuickSearchSession,
  QuickSearchSourceState,
} from "./contracts";
export {
  CMDKQuickSearchService,
  QuickSearch,
  QuickSearchService,
} from "./engine";
export {
  formatHighlightedMatches,
  HighlightText,
  matchQuickSearchText,
  QuickSearchTagIcon,
  tokenizeHighlightedMarkup,
  type HighlightSegment,
  type HighlightTextProps,
  type TextMatchResult,
} from "./highlight";
export { DatabaseRowsQuickSearchSession } from "./impls/database-rows";
export { DatabasesQuickSearchSession } from "./impls/databases";
export { FavoritesQuickSearchSession } from "./impls/favorites";
export { RecentTargetsQuickSearchSession } from "./impls/recent-targets";
export { configureQuickSearchModule } from "./module";
export {
  CMDK,
  QuickSearchContainer,
  QuickSearchModal,
  type CMDKProps,
  type QuickSearchModalProps,
} from "./palette-views";
export {
  RecentWorkspaceItemsService,
  type RecentWorkspaceItem,
} from "./services/recent-workspace-items";
export {
  CollectionsQuickSearchSession,
  CommandsQuickSearchSession,
  CreationQuickSearchSession,
  DocsQuickSearchSession,
  ExternalLinksQuickSearchSession,
  getCuratedCommands,
  isCommandAvailable,
  JournalsQuickSearchSession,
  LinksQuickSearchSession,
  RecentDocsQuickSearchSession,
  TagsQuickSearchSession,
  type CommandEvaluationContext,
  type CreationQuickSearchPayload,
  type DocSearchHitPayload,
  type JournalDateQuickSearchPayload,
  type WorkspaceLinkQuickSearchPayload,
} from "./sources";
