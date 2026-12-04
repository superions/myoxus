// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type * as Y from "yjs";

export type FindMode = "page" | "edgeless";

export type FindSegmentModeScope = "page" | "edgeless" | "both";

export type FindStorageKind = "ytext" | "string-prop";

export type FindTargetKind =
  | "page-title"
  | "page-text"
  | "page-table-cell"
  | "page-code"
  | "page-caption"
  | "edgeless-element-text"
  | "edgeless-group-title"
  | "edgeless-frame-title"
  | "edgeless-text"
  | "edgeless-note-block";

export interface FindCellKey {
  readonly rowId: string;
  readonly columnId: string;
}

export interface FindSegment {
  readonly id: string;
  readonly storage: FindStorageKind;
  readonly targetKind: FindTargetKind;
  readonly blockId?: string;
  readonly elementId?: string;
  readonly noteId?: string;
  readonly frameId?: string;
  readonly cellKey?: FindCellKey;
  readonly propName?: "caption" | "text" | "title";
  readonly yText?: Y.Text;
  readonly getText: () => string;
  readonly modeScope: FindSegmentModeScope;
  readonly isTitle: boolean;
  readonly protected: boolean;
  readonly xywh?: string;
}

export interface FindOptions {
  readonly matchCase: boolean;
  readonly wholeWord: boolean;
  readonly useRegex: boolean;
  readonly preserveCase: boolean;
  readonly inSelection: boolean;
}

export const DEFAULT_FIND_OPTIONS: FindOptions = {
  matchCase: false,
  wholeWord: false,
  useRegex: false,
  preserveCase: false,
  inSelection: false,
};

export interface FindPageTextRange {
  readonly blockId: string;
  readonly start: number;
  readonly end: number;
  readonly cellKey?: FindCellKey;
}

export interface FindSelectionScope {
  readonly pageBlockIds?: ReadonlySet<string>;
  readonly pageTextRange?: FindPageTextRange;
  readonly edgelessIds?: ReadonlySet<string>;
}

export interface FindMatch {
  readonly id: string;
  readonly segment: FindSegment;
  readonly start: number;
  readonly end: number;
  readonly text: string;
  readonly groups?: readonly (string | undefined)[];
  readonly protected: boolean;
  readonly isTitle: boolean;
}

export interface FindResult {
  readonly matches: readonly FindMatch[];
  readonly capped: boolean;
  readonly regexError: string | null;
  readonly otherModeMatchCount: number;
  readonly otherModeHasBodyMatch: boolean;
}

export interface ReplaceSummary {
  readonly replacedCount: number;
  readonly skippedProtectedCount: number;
  readonly skippedReadonlyCount: number;
}

export const MAX_FIND_MATCHES = 10_000;
