// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { LiveData, Service } from "@myoxus/infra";
import * as Y from "yjs";

import type { EditorService } from "../editor/services/editor";
import { findMatchesInStore } from "./engine";
import {
  computeReplacementText,
  replaceAllMatches,
  replaceMatch,
} from "./replace";
import {
  DEFAULT_FIND_OPTIONS,
  type FindMatch,
  type FindMode,
  type FindOptions,
  type FindPageTextRange,
  type FindSegment,
  type FindSelectionScope,
  type ReplaceSummary,
} from "./types";

const REINDEX_DEBOUNCE_MS = 120;

type ActiveAnchor =
  | {
      readonly kind: "ytext";
      readonly segmentId: string;
      readonly yText: Y.Text;
      readonly relPos: Y.RelativePosition;
      readonly fallbackStart: number;
    }
  | {
      readonly kind: "offset";
      readonly segmentId: string;
      readonly start: number;
    };

export interface FindFocusRequest {
  readonly target: "find" | "replace";
  readonly seq: number;
}

export type SelectionScopeProvider = () => FindSelectionScope | null;

function matchesPageTextRange(
  segment: FindSegment,
  range: FindPageTextRange,
): boolean {
  if (segment.blockId !== range.blockId) return false;
  if (range.cellKey) {
    return (
      segment.cellKey?.rowId === range.cellKey.rowId &&
      segment.cellKey?.columnId === range.cellKey.columnId
    );
  }
  return !segment.cellKey;
}

function isSelectionScopeNonEmpty(
  scope: FindSelectionScope | null | undefined,
): boolean {
  if (!scope) return false;
  if (
    scope.pageTextRange &&
    scope.pageTextRange.end > scope.pageTextRange.start
  ) {
    return true;
  }
  if (scope.pageBlockIds && scope.pageBlockIds.size > 0) return true;
  if (scope.edgelessIds && scope.edgelessIds.size > 0) return true;
  return false;
}

/**
 * Document-scoped reactive Find & Replace session owned by `EditorScope`.
 *
 * Shared by `FindReplaceSidecard`, `VirgultumPageEditor`, `VirgultumEdgelessEditor`,
 * and `ReadonlyCanvas` so split-view panes stay strictly isolated and Yjs
 * listeners remain detached whenever the dashlet is closed or collapsed.
 */
export class FindReplaceService extends Service {
  readonly active$ = new LiveData<boolean>(false);
  readonly query$ = new LiveData<string>("");
  readonly replacement$ = new LiveData<string>("");
  readonly options$ = new LiveData<FindOptions>(DEFAULT_FIND_OPTIONS);
  readonly selectionScope$ = new LiveData<FindSelectionScope | null>(null);
  readonly hasSelection$ = new LiveData<boolean>(false);
  readonly matches$ = new LiveData<readonly FindMatch[]>([]);
  readonly capped$ = new LiveData<boolean>(false);
  readonly activeIndex$ = new LiveData<number>(-1);
  readonly otherModeMatchCount$ = new LiveData<number>(0);
  readonly otherModeHasBodyMatch$ = new LiveData<boolean>(false);
  readonly regexError$ = new LiveData<string | null>(null);
  readonly replaceExpanded$ = new LiveData<boolean>(false);
  readonly readonlyNotice$ = new LiveData<boolean>(false);
  readonly jumpSequence$ = new LiveData<number>(0);
  readonly focusRequest$ = new LiveData<FindFocusRequest>({
    target: "find",
    seq: 0,
  });

  private isJournal = false;
  private selectionProviders = new Map<FindMode, SelectionScopeProvider>();
  private lastSelectionScope: FindSelectionScope | null = null;
  private pendingJumpOnActivate = false;
  private activeAnchor: ActiveAnchor | null = null;
  private yDocUnsubscribe: (() => void) | null = null;
  private debounceTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(private readonly editorService: EditorService) {
    super();

    this.isJournal = Boolean(this.editorService.editor.doc.journalDate$.value);

    const modeSub = this.editorService.editor.mode$.subscribe(() => {
      if (!this.active$.value) return;
      this.lastSelectionScope = null;
      this.refreshSelectionAvailability();
      if (this.options$.value.inSelection) {
        // Mode switch invalidates the previous mode's captured selection scope.
        this.options$.next({ ...this.options$.value, inSelection: false });
        this.selectionScope$.next(null);
      }
      this.recompute({ preserveAnchor: false });
      if (this.matches$.value.length > 0) {
        this.triggerJump();
      }
    });

    this.disposables.push(() => {
      modeSub.unsubscribe();
      this.detachTransactionListener();
    });
  }

  get editor() {
    return this.editorService.editor;
  }

  get store() {
    return this.editorService.editor.doc.virgultumDoc;
  }

  get mode(): FindMode {
    return this.editorService.editor.mode$.value === "edgeless"
      ? "edgeless"
      : "page";
  }

  get activeMatch(): FindMatch | null {
    const index = this.activeIndex$.value;
    const matches = this.matches$.value;
    if (index < 0 || index >= matches.length) return null;
    return matches[index] ?? null;
  }

  private get isTrashed(): boolean {
    return Boolean(this.editorService.editor.doc.trash$.value);
  }

  syncContext(context: { isJournal?: boolean }) {
    if (
      context.isJournal !== undefined &&
      context.isJournal !== this.isJournal
    ) {
      this.isJournal = context.isJournal;
      if (this.active$.value) {
        this.recompute({ preserveAnchor: true });
      }
    }
  }

  registerSelectionScopeProvider(
    mode: FindMode,
    provider: SelectionScopeProvider,
  ): () => void {
    this.selectionProviders.set(mode, provider);
    if (this.active$.value && this.mode === mode) {
      this.refreshSelectionAvailability();
    }
    return () => {
      if (this.selectionProviders.get(mode) === provider) {
        this.selectionProviders.delete(mode);
      }
    };
  }

  /**
   * Called by active Page/Edgeless views when editor selection changes so the
   * "Only in selection" toggle stays accurately enabled/disabled without polling.
   */
  notifySelectionChanged(scope?: FindSelectionScope | null) {
    const resolved =
      scope !== undefined
        ? scope
        : (this.selectionProviders.get(this.mode)?.() ?? null);
    const valid = isSelectionScopeNonEmpty(resolved);
    this.lastSelectionScope = valid ? resolved : null;
    this.hasSelection$.next(valid);
  }

  refreshSelectionAvailability(opts?: {
    preserveLastWhenEmpty?: boolean;
  }): FindSelectionScope | null {
    const resolved = this.selectionProviders.get(this.mode)?.() ?? null;
    if (isSelectionScopeNonEmpty(resolved)) {
      this.lastSelectionScope = resolved;
      this.hasSelection$.next(true);
      return resolved;
    }
    if (
      opts?.preserveLastWhenEmpty &&
      isSelectionScopeNonEmpty(this.lastSelectionScope)
    ) {
      this.hasSelection$.next(true);
      return this.lastSelectionScope;
    }
    this.lastSelectionScope = null;
    this.hasSelection$.next(false);
    return null;
  }

  activate(options?: {
    isJournal?: boolean;
    query?: string;
    expandReplace?: boolean;
    jump?: boolean;
    resetOptions?: boolean;
  }) {
    if (options?.isJournal !== undefined) {
      this.isJournal = options.isJournal;
    }
    if (options?.resetOptions) {
      this.options$.next(DEFAULT_FIND_OPTIONS);
      this.selectionScope$.next(null);
    }
    if (options?.expandReplace !== undefined) {
      this.replaceExpanded$.next(options.expandReplace);
    }
    if (options?.query !== undefined) {
      this.query$.next(options.query);
    }
    const shouldJump =
      options?.jump !== undefined ? options.jump : this.pendingJumpOnActivate;
    this.pendingJumpOnActivate = false;

    this.active$.next(true);
    this.attachTransactionListener();
    this.refreshSelectionAvailability({ preserveLastWhenEmpty: true });
    this.recompute({ preserveAnchor: true });
    if (shouldJump && this.matches$.value.length > 0) {
      this.triggerJump();
    }
  }

  deactivate() {
    this.detachTransactionListener();
    this.activeAnchor = null;
    this.lastSelectionScope = null;
    this.pendingJumpOnActivate = false;
    this.active$.next(false);
    this.query$.next("");
    this.matches$.next([]);
    this.capped$.next(false);
    this.activeIndex$.next(-1);
    this.otherModeMatchCount$.next(0);
    this.otherModeHasBodyMatch$.next(false);
    this.regexError$.next(null);
    this.replaceExpanded$.next(false);
    this.readonlyNotice$.next(false);
    this.hasSelection$.next(false);
    if (this.options$.value.inSelection) {
      this.options$.next({ ...this.options$.value, inSelection: false });
      this.selectionScope$.next(null);
    }
  }

  setQuery(query: string, opts?: { jump?: boolean }) {
    if (query === this.query$.value && this.active$.value) {
      if (opts?.jump && this.matches$.value.length > 0) {
        this.triggerJump();
      }
      return;
    }
    this.query$.next(query);
    if (!this.active$.value) {
      if (opts?.jump && query.length > 0) {
        this.pendingJumpOnActivate = true;
      }
      return;
    }
    this.recompute({ preserveAnchor: false });
    if (opts?.jump && this.matches$.value.length > 0) {
      this.triggerJump();
    }
  }

  setReplacement(replacement: string) {
    this.replacement$.next(replacement);
  }

  setOption<K extends keyof FindOptions>(key: K, value: FindOptions[K]) {
    const current = this.options$.value;
    if (current[key] === value) return;

    if (key === "inSelection") {
      if (value) {
        const scope = this.refreshSelectionAvailability({
          preserveLastWhenEmpty: true,
        });
        if (!isSelectionScopeNonEmpty(scope)) {
          return;
        }
        this.selectionScope$.next(scope);
      } else {
        this.selectionScope$.next(null);
      }
    }

    const nextOptions: FindOptions = {
      ...current,
      [key]: value,
    };
    this.options$.next(nextOptions);
    if (this.active$.value) {
      this.recompute({ preserveAnchor: true });
    }
  }

  toggleOption(key: keyof FindOptions) {
    this.setOption(key, !this.options$.value[key]);
  }

  setReplaceExpanded(expanded: boolean) {
    this.replaceExpanded$.next(expanded);
    if (expanded) {
      this.readonlyNotice$.next(false);
    }
  }

  showReadonlyNotice() {
    this.readonlyNotice$.next(true);
  }

  clearReadonlyNotice() {
    this.readonlyNotice$.next(false);
  }

  requestFocus(target: "find" | "replace") {
    this.focusRequest$.next({
      target,
      seq: this.focusRequest$.value.seq + 1,
    });
  }

  triggerJump() {
    this.jumpSequence$.next(this.jumpSequence$.value + 1);
  }

  selectIndex(index: number, opts?: { jump?: boolean }) {
    const matches = this.matches$.value;
    if (matches.length === 0) {
      this.activeIndex$.next(-1);
      this.activeAnchor = null;
      return;
    }
    const clamped =
      ((index % matches.length) + matches.length) % matches.length;
    this.activeIndex$.next(clamped);
    this.captureAnchor(matches[clamped] ?? null);
    if (opts?.jump ?? true) {
      this.triggerJump();
    }
  }

  next() {
    const count = this.matches$.value.length;
    if (count === 0) return;
    const current = this.activeIndex$.value;
    const nextIndex = current < 0 ? 0 : (current + 1) % count;
    this.selectIndex(nextIndex, { jump: true });
  }

  previous() {
    const count = this.matches$.value.length;
    if (count === 0) return;
    const current = this.activeIndex$.value;
    const prevIndex = current <= 0 ? count - 1 : current - 1;
    this.selectIndex(prevIndex, { jump: true });
  }

  selectFirstInBlock(blockId: string, opts?: { jump?: boolean }): boolean {
    const matches = this.matches$.value;
    const idx = matches.findIndex(
      (m) => m.segment.blockId === blockId || m.segment.elementId === blockId,
    );
    if (idx < 0) return false;
    this.selectIndex(idx, { jump: opts?.jump ?? true });
    return true;
  }

  selectFirstBodyMatch(opts?: { jump?: boolean }): boolean {
    const matches = this.matches$.value;
    const idx = matches.findIndex((m) => !m.isTitle);
    if (idx < 0) return false;
    this.selectIndex(idx, { jump: opts?.jump ?? true });
    return true;
  }

  replaceActive(): ReplaceSummary {
    const match = this.activeMatch;
    if (!match) {
      return {
        replacedCount: 0,
        skippedProtectedCount: 0,
        skippedReadonlyCount: 0,
      };
    }

    const previousMatches = this.matches$.value;
    const previousIndex = this.activeIndex$.value;
    const beforeSegments = new Set<string>();
    for (let i = 0; i < previousIndex; i += 1) {
      const segId = previousMatches[i]?.segment.id;
      if (segId && segId !== match.segment.id) {
        beforeSegments.add(segId);
      }
    }

    const nextText = computeReplacementText(
      match,
      this.replacement$.value,
      this.options$.value,
    );
    const scopeSegment = this.findScopedSegment([match]);
    const scopeLenBefore = scopeSegment?.getText().length ?? null;

    const summary = replaceMatch(
      this.store,
      match,
      this.replacement$.value,
      this.options$.value,
      {
        trashed: this.isTrashed,
        capped: this.capped$.value,
      },
    );

    if (summary.replacedCount === 0 && summary.skippedProtectedCount > 0) {
      // Advance past a protected match when user triggers single Replace.
      const nextEditable = this.findNextEditableIndex(
        previousMatches,
        previousIndex + 1,
      );
      if (nextEditable >= 0) {
        this.selectIndex(nextEditable, { jump: true });
      }
      return summary;
    }

    if (summary.replacedCount > 0) {
      this.adjustScopedRangeLength(scopeSegment, scopeLenBefore);
      this.clearDebounceTimer();
      const result = this.runScan();
      const nextIndex = this.findNextMatchAfterReplacement(
        result.matches,
        match.segment.id,
        match.start + nextText.length,
        beforeSegments,
      );
      this.applyScanResult(result, {
        preferredIndex: nextIndex,
      });
      if (this.matches$.value.length > 0) {
        this.triggerJump();
      }
      return summary;
    }

    // Stale match (e.g. concurrent edit during debounce window): refresh immediately.
    if (summary.skippedReadonlyCount === 0 && !this.capped$.value) {
      this.clearDebounceTimer();
      this.recompute({ preserveAnchor: true });
    }

    return summary;
  }

  replaceAll(): ReplaceSummary {
    const matches = this.matches$.value;
    const scopeSegment = this.findScopedSegment(matches);
    const scopeLenBefore = scopeSegment?.getText().length ?? null;

    const summary = replaceAllMatches(
      this.store,
      matches,
      this.replacement$.value,
      this.options$.value,
      {
        trashed: this.isTrashed,
        capped: this.capped$.value,
      },
    );

    if (summary.replacedCount > 0) {
      this.adjustScopedRangeLength(scopeSegment, scopeLenBefore);
      this.clearDebounceTimer();
      this.recompute({ preserveAnchor: false });
    } else if (
      summary.skippedReadonlyCount === 0 &&
      summary.skippedProtectedCount === 0 &&
      matches.length > 0 &&
      !this.capped$.value
    ) {
      this.clearDebounceTimer();
      this.recompute({ preserveAnchor: true });
    }

    return summary;
  }

  /**
   * Synchronous recompute entry point (also useful in tests and immediate transitions).
   */
  recompute(opts?: { preserveAnchor?: boolean }) {
    const result = this.runScan();
    this.applyScanResult(result, {
      preserveAnchor: opts?.preserveAnchor ?? true,
    });
  }

  private runScan() {
    const options = this.options$.value;
    return findMatchesInStore(this.store, this.query$.value, options, {
      mode: this.mode,
      isJournal: this.isJournal,
      selectionScope: options.inSelection ? this.selectionScope$.value : null,
    });
  }

  private applyScanResult(
    result: ReturnType<typeof findMatchesInStore>,
    opts: { preserveAnchor?: boolean; preferredIndex?: number },
  ) {
    this.matches$.next(result.matches);
    this.capped$.next(result.capped);
    this.regexError$.next(result.regexError);
    this.otherModeMatchCount$.next(result.otherModeMatchCount);
    this.otherModeHasBodyMatch$.next(result.otherModeHasBodyMatch);

    if (result.matches.length === 0) {
      this.activeIndex$.next(-1);
      this.activeAnchor = null;
      return;
    }

    if (opts.preferredIndex !== undefined && opts.preferredIndex >= 0) {
      const idx = Math.min(opts.preferredIndex, result.matches.length - 1);
      this.activeIndex$.next(idx);
      this.captureAnchor(result.matches[idx] ?? null);
      return;
    }

    if (opts.preserveAnchor && this.activeAnchor) {
      const resolvedIndex = this.resolveAnchoredIndex(
        result.matches,
        this.activeAnchor,
      );
      if (resolvedIndex >= 0) {
        this.activeIndex$.next(resolvedIndex);
        this.captureAnchor(result.matches[resolvedIndex] ?? null);
        return;
      }
    }

    const current = this.activeIndex$.value;
    const fallback =
      opts.preserveAnchor && current >= 0 && current < result.matches.length
        ? current
        : 0;
    this.activeIndex$.next(fallback);
    this.captureAnchor(result.matches[fallback] ?? null);
  }

  private findScopedSegment(matches: readonly FindMatch[]): FindSegment | null {
    if (!this.options$.value.inSelection) return null;
    const range = this.selectionScope$.value?.pageTextRange;
    if (!range) return null;
    return (
      matches.find((m) => matchesPageTextRange(m.segment, range))?.segment ??
      null
    );
  }

  private adjustScopedRangeLength(
    segment: FindSegment | null,
    lengthBefore: number | null,
  ) {
    if (!segment || lengthBefore === null || !this.options$.value.inSelection) {
      return;
    }
    const scope = this.selectionScope$.value;
    const range = scope?.pageTextRange;
    if (!scope || !range) return;
    const delta = segment.getText().length - lengthBefore;
    if (delta === 0) return;
    this.selectionScope$.next({
      ...scope,
      pageTextRange: {
        ...range,
        end: Math.max(range.start, range.end + delta),
      },
    });
  }

  private findNextMatchAfterReplacement(
    matches: readonly FindMatch[],
    replacedSegmentId: string,
    minStart: number,
    beforeSegments: ReadonlySet<string>,
  ): number {
    if (matches.length === 0) return -1;
    for (let i = 0; i < matches.length; i += 1) {
      const m = matches[i]!;
      if (m.segment.id === replacedSegmentId) {
        if (m.start >= minStart) return i;
      } else if (!beforeSegments.has(m.segment.id)) {
        return i;
      }
    }
    return 0;
  }

  private findNextEditableIndex(
    matches: readonly FindMatch[],
    startFrom: number,
  ): number {
    if (matches.length === 0) return -1;
    for (let offset = 0; offset < matches.length; offset += 1) {
      const idx = (startFrom + offset) % matches.length;
      if (!matches[idx]?.protected) return idx;
    }
    return -1;
  }

  private captureAnchor(match: FindMatch | null) {
    if (!match) {
      this.activeAnchor = null;
      return;
    }
    if (match.segment.storage === "ytext" && match.segment.yText) {
      try {
        const relPos = Y.createRelativePositionFromTypeIndex(
          match.segment.yText,
          match.start,
        );
        this.activeAnchor = {
          kind: "ytext",
          segmentId: match.segment.id,
          yText: match.segment.yText,
          relPos,
          fallbackStart: match.start,
        };
        return;
      } catch {
        // Fallback to plain offset if RelativePosition creation is unavailable.
      }
    }
    this.activeAnchor = {
      kind: "offset",
      segmentId: match.segment.id,
      start: match.start,
    };
  }

  private resolveAnchoredIndex(
    matches: readonly FindMatch[],
    anchor: ActiveAnchor,
  ): number {
    let targetOffset =
      anchor.kind === "ytext" ? anchor.fallbackStart : anchor.start;

    if (anchor.kind === "ytext") {
      try {
        const abs = Y.createAbsolutePositionFromRelativePosition(
          anchor.relPos,
          this.store.spaceDoc,
        );
        if (abs && abs.type === anchor.yText) {
          targetOffset = abs.index;
        }
      } catch {
        // Keep fallbackStart.
      }
    }

    let bestIndex = -1;
    let bestDistance = Number.POSITIVE_INFINITY;
    for (let i = 0; i < matches.length; i += 1) {
      const match = matches[i]!;
      if (match.segment.id !== anchor.segmentId) continue;
      if (match.start === targetOffset) return i;
      const dist = Math.abs(match.start - targetOffset);
      if (dist < bestDistance) {
        bestDistance = dist;
        bestIndex = i;
      }
    }
    return bestIndex;
  }

  private attachTransactionListener() {
    if (this.yDocUnsubscribe) return;
    const spaceDoc = this.store.spaceDoc;
    const handler = (trx: Y.Transaction) => {
      if (!this.active$.value) return;
      if (!this.query$.value) return;
      if (trx.changed.size === 0) return;
      this.scheduleDebouncedRecompute();
    };
    spaceDoc.on("afterTransaction", handler);
    this.yDocUnsubscribe = () => {
      spaceDoc.off("afterTransaction", handler);
    };
  }

  private detachTransactionListener() {
    this.clearDebounceTimer();
    this.yDocUnsubscribe?.();
    this.yDocUnsubscribe = null;
  }

  private clearDebounceTimer() {
    if (this.debounceTimer !== null) {
      clearTimeout(this.debounceTimer);
      this.debounceTimer = null;
    }
  }

  private scheduleDebouncedRecompute() {
    this.clearDebounceTimer();
    this.debounceTimer = setTimeout(() => {
      this.debounceTimer = null;
      if (!this.active$.value) return;
      this.recompute({ preserveAnchor: true });
    }, REINDEX_DEBOUNCE_MS);
  }
}
