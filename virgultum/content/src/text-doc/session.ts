// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import {
  parsePlainTextToWordClipboard,
  parseSanitizedWordClipboardHtml,
  type WordClipboardSlice,
} from "./clipboard";
import { sanitizeWordUrl, type WordUrlSanitizeResult } from "./sanitize";
import {
  attachRelPosToSelection,
  type AwarenessLike,
  isCollapsedWordSelection,
  normalizeTextSelectionOrder,
  TextDocAwarenessTracker,
  type TextDocRemotePeerSelection,
  type TextDocSelection,
  type TextDocTextSelection,
} from "./selection";
import {
  BODY_STORY_ID,
  clampUtf16Offset,
  CLEARABLE_CHAR_PROP_KEYS,
  clearParagraphRangeFormatting,
  deleteInlineEmbedAtOffset,
  deleteRangeInParagraph,
  deleteStoryBlock,
  ensureListNumIdForKind,
  ensureTextDocRoot,
  extractParagraphText,
  extractStoryText,
  formatParagraphRange,
  getParagraphYText,
  getStoryBlock,
  getTextDocMeta,
  getTextDocObjects,
  getTextDocRevisions,
  getTextDocRoot,
  getTextDocStories,
  insertParagraph,
  type InsertInlineObjectOptions,
  type InsertParagraphOptions,
  type InsertParagraphResult,
  listOrderedStoryBlocks,
  mergeParagraphWithNext,
  type MergeParagraphResult,
  setParagraphMark,
  setParagraphProps,
  splitParagraph,
  type SplitParagraphOptions,
  type SplitParagraphResult,
  toggleParagraphList,
  type TextDocBlock,
  type TextDocCharProps,
  type TextDocInlineObject,
  type TextDocParaProps,
} from "./story-ops";
import {
  TEXT_DOC_LOCAL_ORIGIN,
  TEXT_DOC_REVISION_RECONCILE_ORIGIN,
  TEXT_DOC_SETTINGS_ORIGIN,
  TextDocUndoController,
} from "./undo";
import {
  acceptAllRevisions,
  acceptRevision,
  attachRevisionUndoReconciler,
  getRevisionMeta,
  isTrackChangesEnabled,
  isTrackChangesLocked,
  rejectAllRevisions,
  rejectRevision,
  setTrackChangesEnabled,
  trackedDeleteParagraphMark,
  trackedDeleteRange,
  trackedDeleteTableRow,
  trackedFormatParagraphMark,
  trackedFormatParagraphProps,
  trackedFormatRange,
  trackedInsertBreak,
  trackedInsertInlineObject,
  trackedInsertParagraph,
  trackedInsertText,
  trackedSplitParagraph,
  type TextDocRevisionActor,
  type TextDocRevisionMutationResult,
} from "./track-changes";

export interface TextDocSessionOptions {
  readonly localOrigin?: unknown;
  readonly extraTrackedOrigins?: readonly unknown[];
  readonly captureTimeoutMs?: number;
  readonly readonly?: boolean;
  readonly ensureRoot?: boolean;
  /** Default author display name for Track Changes revisions when awareness has none. */
  readonly actorName?: string;
}

export interface TextDocSelectionCommitEvent {
  readonly selection: TextDocSelection;
  readonly session: TextDocSession;
}

export type TextDocSelectionCommitHook = (
  event: TextDocSelectionCommitEvent,
) => void;

export interface TextDocPasteImageEvent {
  readonly files: readonly File[];
  readonly selection: TextDocSelection | null;
  readonly session: TextDocSession;
}

export type TextDocPasteImageHook = (
  event: TextDocPasteImageEvent,
) => Promise<boolean> | boolean;

export interface TextDocNewCommentEvent {
  readonly selection: TextDocSelection | null;
  readonly quote?: string;
  readonly session: TextDocSession;
}

export type TextDocNewCommentHook = (
  event: TextDocNewCommentEvent,
) => Promise<boolean> | boolean;

export interface TextDocPasteInput {
  readonly html?: string;
  readonly text?: string;
  readonly files?: readonly File[];
}

export interface TextDocPasteResult {
  readonly pasted: boolean;
  readonly reason?: string;
  readonly blockedUrls: number;
  readonly blockedExternalImages: number;
  readonly truncated: boolean;
}

/**
 * Protocol-agnostic collaborative Word document session bound directly to a
 * single `Y.Doc` (`myoxus:text-doc` root) and structural `AwarenessLike`.
 */
export class TextDocSession {
  readonly localOrigin: unknown;
  readonly undoController: TextDocUndoController;
  readonly awarenessTracker: TextDocAwarenessTracker;
  private readonly listeners = new Set<() => void>();
  private readonly selectionCommitHooks = new Set<TextDocSelectionCommitHook>();
  private readonly pasteImageHooks = new Set<TextDocPasteImageHook>();
  private readonly newCommentHooks = new Set<TextDocNewCommentHook>();
  private readonly detachRevisionUndoReconciler: () => void;
  private readonly fallbackActorName: string;
  private lastLocalInsertRevId: string | null = null;
  private lastLocalDeleteRevId: string | null = null;
  private currentSelection: TextDocSelection | null = null;
  private readonlyState: boolean;
  private disposed = false;

  private readonly handleAfterTransaction = (txn: Y.Transaction) => {
    if (this.disposed) return;
    if (txn.changed.size > 0) {
      this.notify();
    }
  };

  private readonly handleAwarenessOrUndoChange = () => {
    if (this.disposed) return;
    this.notify();
  };

  constructor(
    readonly ydoc: Y.Doc,
    readonly awareness?: AwarenessLike,
    options: TextDocSessionOptions = {},
  ) {
    this.localOrigin = options.localOrigin ?? TEXT_DOC_LOCAL_ORIGIN;
    this.readonlyState = Boolean(options.readonly);
    this.fallbackActorName = options.actorName?.trim() || "Unknown";

    if (options.ensureRoot !== false) {
      ensureTextDocRoot(ydoc, "text-doc:init");
    }

    this.undoController = new TextDocUndoController(ydoc, {
      localOrigin: this.localOrigin,
      extraTrackedOrigins: options.extraTrackedOrigins,
      captureTimeoutMs: options.captureTimeoutMs,
      ensureRoot: options.ensureRoot !== false,
      getSelection: () => this.currentSelection,
      onRestoreSelection: (selection) => {
        this.setSelection(selection);
      },
    });

    this.awarenessTracker = new TextDocAwarenessTracker(ydoc, awareness);
    this.detachRevisionUndoReconciler = attachRevisionUndoReconciler(
      ydoc,
      this.undoController,
    );

    this.ydoc.on("afterTransaction", this.handleAfterTransaction);
    this.undoController.onChange(this.handleAwarenessOrUndoChange);
    this.awarenessTracker.subscribe(this.handleAwarenessOrUndoChange);
  }

  get readonly(): boolean {
    return this.readonlyState;
  }

  setReadonly(readonly: boolean): void {
    if (this.readonlyState === readonly) return;
    this.readonlyState = readonly;
    this.notify();
  }

  get root(): Y.Map<unknown> | undefined {
    return getTextDocRoot(this.ydoc);
  }

  get meta(): Y.Map<unknown> | undefined {
    return getTextDocMeta(this.ydoc);
  }

  get revisions(): Y.Map<unknown> | undefined {
    return getTextDocRevisions(this.ydoc);
  }

  get stories(): Y.Map<unknown> | undefined {
    return getTextDocStories(this.ydoc);
  }

  get objects(): Y.Map<unknown> | undefined {
    return getTextDocObjects(this.ydoc);
  }

  get selection(): TextDocSelection | null {
    return this.currentSelection;
  }

  setSelection(selection: TextDocSelection | null): void {
    if (this.disposed) return;
    const enriched = selection
      ? attachRelPosToSelection(this.ydoc, selection)
      : null;
    this.currentSelection = enriched;
    this.awarenessTracker.publishLocalSelection(enriched);
    this.notify();
  }

  /**
   * Commit a completed user selection gesture (e.g. pointer-up or keyboard
   * selection release) and notify registered Format Painter / selection-commit
   * hooks.
   */
  commitSelection(selection: TextDocSelection): void {
    if (this.disposed) return;
    this.setSelection(selection);
    const committed = this.currentSelection ?? selection;
    for (const hook of this.selectionCommitHooks) {
      hook({ selection: committed, session: this });
    }
  }

  registerSelectionCommitHook(hook: TextDocSelectionCommitHook): () => void {
    this.selectionCommitHooks.add(hook);
    return () => {
      this.selectionCommitHooks.delete(hook);
    };
  }

  registerPasteImageHook(hook: TextDocPasteImageHook): () => void {
    this.pasteImageHooks.add(hook);
    return () => {
      this.pasteImageHooks.delete(hook);
    };
  }

  registerNewCommentHook(hook: TextDocNewCommentHook): () => void {
    this.newCommentHooks.add(hook);
    if (!this.disposed) {
      this.notify();
    }
    return () => {
      if (this.newCommentHooks.delete(hook) && !this.disposed) {
        this.notify();
      }
    };
  }

  hasNewCommentHook(): boolean {
    return this.newCommentHooks.size > 0;
  }

  async requestNewComment(quote?: string): Promise<boolean> {
    if (this.disposed || this.newCommentHooks.size === 0) return false;
    const event: TextDocNewCommentEvent = {
      selection: this.currentSelection,
      ...(quote !== undefined ? { quote } : {}),
      session: this,
    };
    for (const hook of this.newCommentHooks) {
      const handled = await hook(event);
      if (handled) return true;
    }
    return false;
  }

  getRemoteSelections(): TextDocRemotePeerSelection[] {
    return this.awarenessTracker.getRemoteSelections();
  }

  getOrderedBlocks(storyId: string = BODY_STORY_ID): TextDocBlock[] {
    return listOrderedStoryBlocks(this.ydoc, storyId);
  }

  getBlock(storyId: string, blockId: string): TextDocBlock | undefined {
    return getStoryBlock(this.ydoc, storyId, blockId);
  }

  getPlainText(
    storyId: string = BODY_STORY_ID,
    mode: "plain" | "final" = "plain",
  ): string {
    return extractStoryText(this.ydoc, storyId, mode);
  }

  getParagraphPlainText(
    storyId: string,
    blockId: string,
    mode: "plain" | "final" = "plain",
  ): string {
    return extractParagraphText(this.ydoc, storyId, blockId, mode);
  }

  transactLocal<T>(fn: () => T): T {
    this.assertWritable();
    return this.ydoc.transact(fn, this.localOrigin);
  }

  transactWithOrigin<T>(origin: unknown, fn: () => T): T {
    this.assertWritable();
    return this.ydoc.transact(fn, origin);
  }

  /** Resolve the live author metadata for Track Changes revisions. */
  getRevisionActor(): TextDocRevisionActor {
    const localState = this.awareness?.getLocalState();
    const rawUser =
      localState && typeof localState.user === "object" && localState.user
        ? (localState.user as { name?: unknown })
        : null;
    const liveName =
      typeof rawUser?.name === "string" && rawUser.name.trim().length > 0
        ? rawUser.name.trim()
        : this.fallbackActorName;
    return {
      author: liveName,
      date: new Date().toISOString(),
    };
  }

  /** True when Track Changes is enabled or enforced via `w:edit="trackedChanges"`. */
  isTrackingChanges(): boolean {
    return isTrackChangesEnabled(this.ydoc) || isTrackChangesLocked(this.ydoc);
  }

  /** True when `w:documentProtection w:edit="trackedChanges"` locks Track Changes on. */
  isTrackChangesLocked(): boolean {
    return isTrackChangesLocked(this.ydoc);
  }

  /** Enable or disable Track Changes recording (respecting document protection). */
  setTrackChangesEnabled(enabled: boolean): void {
    this.assertWritable();
    setTrackChangesEnabled(this.ydoc, enabled, {
      origin: TEXT_DOC_SETTINGS_ORIGIN,
      respectProtection: true,
    });
    if (!enabled) {
      this.lastLocalInsertRevId = null;
      this.lastLocalDeleteRevId = null;
    }
  }

  acceptRevision(revId: string): TextDocRevisionMutationResult {
    this.assertWritable();
    const res = acceptRevision(this.ydoc, revId, {
      origin: TEXT_DOC_REVISION_RECONCILE_ORIGIN,
      undo: this.undoController,
      respectProtection: true,
    });
    if (res.changed) {
      this.lastLocalInsertRevId = null;
      this.lastLocalDeleteRevId = null;
    }
    return res;
  }

  rejectRevision(revId: string): TextDocRevisionMutationResult {
    this.assertWritable();
    const res = rejectRevision(this.ydoc, revId, {
      origin: TEXT_DOC_REVISION_RECONCILE_ORIGIN,
      undo: this.undoController,
      respectProtection: true,
    });
    if (res.changed) {
      this.lastLocalInsertRevId = null;
      this.lastLocalDeleteRevId = null;
    }
    return res;
  }

  acceptAllRevisions(): TextDocRevisionMutationResult {
    this.assertWritable();
    const res = acceptAllRevisions(this.ydoc, {
      origin: TEXT_DOC_REVISION_RECONCILE_ORIGIN,
      undo: this.undoController,
      respectProtection: true,
    });
    if (res.changed) {
      this.lastLocalInsertRevId = null;
      this.lastLocalDeleteRevId = null;
    }
    return res;
  }

  rejectAllRevisions(): TextDocRevisionMutationResult {
    this.assertWritable();
    const res = rejectAllRevisions(this.ydoc, {
      origin: TEXT_DOC_REVISION_RECONCILE_ORIGIN,
      undo: this.undoController,
      respectProtection: true,
    });
    if (res.changed) {
      this.lastLocalInsertRevId = null;
      this.lastLocalDeleteRevId = null;
    }
    return res;
  }

  private resolveCoalescedInsertRevId(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    author: string,
  ): string | undefined {
    const candidate = this.lastLocalInsertRevId;
    if (!candidate) return undefined;
    const meta = getRevisionMeta(this.ydoc, candidate);
    if (!meta || meta.kind !== "insert" || meta.author !== author) {
      this.lastLocalInsertRevId = null;
      return undefined;
    }
    const ytext = getParagraphYText(this.ydoc, storyId, blockId);
    if (!ytext || utf16Offset <= 0) return undefined;
    let cursor = 0;
    for (const op of ytext.toDelta() as Array<{
      insert?: unknown;
      attributes?: Record<string, unknown>;
    }>) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const end = cursor + len;
      if (utf16Offset > cursor && utf16Offset <= end) {
        return op.attributes?.ins === candidate && !op.attributes?.del
          ? candidate
          : undefined;
      }
      cursor = end;
    }
    return undefined;
  }

  private resolveCoalescedDeleteRevId(
    storyId: string,
    blockId: string,
    startOffset: number,
    endOffset: number,
    author: string,
  ): string | undefined {
    const candidate = this.lastLocalDeleteRevId;
    if (!candidate) return undefined;
    const meta = getRevisionMeta(this.ydoc, candidate);
    if (!meta || meta.kind !== "delete" || meta.author !== author) {
      this.lastLocalDeleteRevId = null;
      return undefined;
    }
    const ytext = getParagraphYText(this.ydoc, storyId, blockId);
    if (!ytext) return undefined;
    let cursor = 0;
    for (const op of ytext.toDelta() as Array<{
      insert?: unknown;
      attributes?: Record<string, unknown>;
    }>) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const end = cursor + len;
      if (
        (end === startOffset || cursor === endOffset) &&
        op.attributes?.del === candidate
      ) {
        return candidate;
      }
      cursor = end;
    }
    return undefined;
  }

  insertText(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    text: string,
    attrs?: TextDocCharProps,
    options?: { readonly exactAttrs?: boolean },
  ): number {
    this.assertWritable();
    const tracking = this.isTrackingChanges();
    const actor = this.getRevisionActor();
    const reuseRevId = tracking
      ? this.resolveCoalescedInsertRevId(
          storyId,
          blockId,
          utf16Offset,
          actor.author,
        )
      : undefined;
    // Always route through `trackedInsertText` so `trackChanges: false` also
    // explicitly clears inherited `ins`/`del`/`fmtChange` attributes after a
    // revised run in Y.Text.
    const res = trackedInsertText(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      text,
      attrs,
      actor,
      {
        origin: this.localOrigin,
        trackChanges: tracking,
        ...(reuseRevId ? { revId: reuseRevId } : {}),
        ...(options?.exactAttrs ? { exactAttrs: true } : {}),
      },
    );
    if (res.revId) {
      this.lastLocalInsertRevId = res.revId;
    }
    return res.nextOffset;
  }

  deleteRangeWithResult(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    length: number,
    options: { readonly collapseOwnInsert?: boolean } = {},
  ): {
    readonly revId?: string;
    readonly deletedPhysically: boolean;
    readonly removedCount: number;
    readonly endOffsetAfter: number;
  } {
    this.assertWritable();
    const ytext = getParagraphYText(this.ydoc, storyId, blockId);
    const beforeLen = ytext?.length ?? 0;
    const start = ytext ? clampUtf16Offset(ytext, utf16Offset) : utf16Offset;
    const effectiveLen = ytext
      ? Math.max(0, clampUtf16Offset(ytext, start + length) - start)
      : Math.max(0, length);
    if (this.isTrackingChanges()) {
      const actor = this.getRevisionActor();
      const reuseRevId = this.resolveCoalescedDeleteRevId(
        storyId,
        blockId,
        start,
        start + effectiveLen,
        actor.author,
      );
      const res = trackedDeleteRange(
        this.ydoc,
        storyId,
        blockId,
        start,
        effectiveLen,
        actor,
        {
          origin: this.localOrigin,
          trackChanges: true,
          collapseOwnInsert: options.collapseOwnInsert ?? true,
          ...(reuseRevId ? { revId: reuseRevId } : {}),
        },
      );
      if (res.revId) {
        this.lastLocalDeleteRevId = res.revId;
      }
      const afterLen = ytext?.length ?? beforeLen;
      const removedCount = Math.max(0, beforeLen - afterLen);
      return {
        ...(res.revId ? { revId: res.revId } : {}),
        deletedPhysically: res.deletedPhysically,
        removedCount,
        endOffsetAfter: start + Math.max(0, effectiveLen - removedCount),
      };
    }
    deleteRangeInParagraph(
      this.ydoc,
      storyId,
      blockId,
      start,
      effectiveLen,
      this.localOrigin,
    );
    const afterLen = ytext?.length ?? beforeLen;
    const removedCount = Math.max(0, beforeLen - afterLen);
    return {
      deletedPhysically: true,
      removedCount,
      endOffsetAfter: start,
    };
  }

  deleteRange(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    length: number,
  ): void {
    this.deleteRangeWithResult(storyId, blockId, utf16Offset, length);
  }

  formatRange(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    length: number,
    attrs: Record<string, unknown>,
  ): void {
    this.assertWritable();
    if (this.isTrackingChanges()) {
      trackedFormatRange(
        this.ydoc,
        storyId,
        blockId,
        utf16Offset,
        length,
        attrs as Partial<Record<keyof TextDocCharProps, unknown>>,
        this.getRevisionActor(),
        {
          origin: this.localOrigin,
          trackChanges: true,
        },
      );
      return;
    }
    formatParagraphRange(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      length,
      attrs,
      this.localOrigin,
    );
  }

  clearRangeFormatting(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    length: number,
  ): void {
    this.assertWritable();
    if (this.isTrackingChanges()) {
      const clearPatch: Partial<Record<keyof TextDocCharProps, unknown>> = {};
      for (const key of CLEARABLE_CHAR_PROP_KEYS) {
        clearPatch[key] = null;
      }
      trackedFormatRange(
        this.ydoc,
        storyId,
        blockId,
        utf16Offset,
        length,
        clearPatch,
        this.getRevisionActor(),
        {
          origin: this.localOrigin,
          trackChanges: true,
        },
      );
      return;
    }
    clearParagraphRangeFormatting(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      length,
      this.localOrigin,
    );
  }

  insertSanitizedLink(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    length: number,
    rawUrl: string,
    tooltip?: string,
  ): WordUrlSanitizeResult {
    this.assertWritable();
    const check = sanitizeWordUrl(rawUrl);
    if (!check.ok) {
      return check;
    }
    const attrs: Record<string, unknown> = { link: check.href };
    if (tooltip && tooltip.trim().length > 0) {
      attrs.linkTooltip = tooltip.trim();
    }
    formatParagraphRange(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      length,
      attrs,
      this.localOrigin,
    );
    return check;
  }

  insertParagraph(
    storyId: string = BODY_STORY_ID,
    options: Omit<InsertParagraphOptions, "origin"> = {},
  ): InsertParagraphResult {
    this.assertWritable();
    if (this.isTrackingChanges()) {
      return trackedInsertParagraph(
        this.ydoc,
        storyId,
        this.getRevisionActor(),
        {
          ...options,
          origin: this.localOrigin,
          trackChanges: true,
        },
      );
    }
    return insertParagraph(this.ydoc, storyId, {
      ...options,
      origin: this.localOrigin,
    });
  }

  splitParagraph(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    options: Omit<SplitParagraphOptions, "origin"> = {},
  ): SplitParagraphResult {
    this.assertWritable();
    if (this.isTrackingChanges()) {
      return trackedSplitParagraph(
        this.ydoc,
        storyId,
        blockId,
        utf16Offset,
        this.getRevisionActor(),
        {
          ...options,
          origin: this.localOrigin,
          trackChanges: true,
        },
      );
    }
    return splitParagraph(this.ydoc, storyId, blockId, utf16Offset, {
      ...options,
      origin: this.localOrigin,
    });
  }

  mergeWithNextParagraph(
    storyId: string,
    blockId: string,
  ): MergeParagraphResult | null {
    this.assertWritable();
    if (this.isTrackingChanges()) {
      const ytext = getParagraphYText(this.ydoc, storyId, blockId);
      const joinOffset = ytext?.length ?? 0;
      const blocks = listOrderedStoryBlocks(this.ydoc, storyId);
      const idx = blocks.findIndex((b) => b.blockId === blockId);
      const next = idx >= 0 ? blocks[idx + 1] : undefined;
      if (!next || next.kind !== "para") return null;
      trackedDeleteParagraphMark(
        this.ydoc,
        storyId,
        blockId,
        this.getRevisionActor(),
        {
          origin: this.localOrigin,
          trackChanges: true,
        },
      );
      return {
        mergedBlockId: blockId,
        removedBlockId: next.blockId,
        joinOffset,
      };
    }
    return mergeParagraphWithNext(
      this.ydoc,
      storyId,
      blockId,
      this.localOrigin,
    );
  }

  deleteBlock(storyId: string, blockId: string): boolean {
    this.assertWritable();
    return deleteStoryBlock(this.ydoc, storyId, blockId, this.localOrigin);
  }

  setParagraphProps(
    storyId: string,
    blockId: string,
    patch: Partial<Record<keyof TextDocParaProps, unknown>>,
  ): void {
    this.assertWritable();
    if (this.isTrackingChanges()) {
      trackedFormatParagraphProps(
        this.ydoc,
        storyId,
        blockId,
        patch,
        this.getRevisionActor(),
        {
          origin: this.localOrigin,
          trackChanges: true,
        },
      );
      return;
    }
    setParagraphProps(this.ydoc, storyId, blockId, patch, this.localOrigin);
  }

  setParagraphMark(
    storyId: string,
    blockId: string,
    patch: Partial<Record<keyof TextDocCharProps, unknown>>,
  ): void {
    this.assertWritable();
    if (this.isTrackingChanges()) {
      trackedFormatParagraphMark(
        this.ydoc,
        storyId,
        blockId,
        patch,
        this.getRevisionActor(),
        {
          origin: this.localOrigin,
          trackChanges: true,
        },
      );
      return;
    }
    setParagraphMark(this.ydoc, storyId, blockId, patch, this.localOrigin);
  }

  toggleList(
    storyId: string,
    blockId: string,
    listKind: "bullet" | "decimal" | "none",
    level = 0,
  ): void {
    this.assertWritable();
    if (this.isTrackingChanges()) {
      const clampedLevel = Math.max(0, Math.min(8, Math.floor(level)));
      this.transactLocal(() => {
        if (listKind === "none") {
          this.setParagraphProps(storyId, blockId, { numbering: null });
          return;
        }
        const targetNumId = ensureListNumIdForKind(
          this.ydoc,
          listKind,
          this.localOrigin,
        );
        if (targetNumId === undefined) return;
        this.setParagraphProps(storyId, blockId, {
          numbering: { num: targetNumId, level: clampedLevel },
        });
      });
      return;
    }
    toggleParagraphList(
      this.ydoc,
      storyId,
      blockId,
      listKind,
      level,
      this.localOrigin,
    );
  }

  insertInlineObject(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    objectPayload: TextDocInlineObject,
    options: Omit<InsertInlineObjectOptions, "origin"> = {},
  ): string {
    this.assertWritable();
    return trackedInsertInlineObject(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      objectPayload,
      this.getRevisionActor(),
      {
        ...options,
        origin: this.localOrigin,
        trackChanges: this.isTrackingChanges(),
      },
    ).objId;
  }

  insertBreak(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    breakType: "page" | "column",
    attrs?: TextDocCharProps,
  ): number {
    this.assertWritable();
    return trackedInsertBreak(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      breakType,
      this.getRevisionActor(),
      {
        attrs,
        origin: this.localOrigin,
        trackChanges: this.isTrackingChanges(),
      },
    ).nextOffset;
  }

  deleteInlineEmbed(
    storyId: string,
    blockId: string,
    utf16Offset: number,
  ): boolean {
    this.assertWritable();
    if (this.isTrackingChanges()) {
      this.deleteRangeWithResult(storyId, blockId, utf16Offset, 1);
      return true;
    }
    return deleteInlineEmbedAtOffset(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      this.localOrigin,
    );
  }

  /**
   * Handle clipboard paste using registered image-paste hooks for image files
   * and detached `DOMParser` HTML allowlisting / plain text otherwise.
   */
  async pasteClipboardData(
    input: TextDocPasteInput,
  ): Promise<TextDocPasteResult> {
    if (this.disposed || this.readonlyState) {
      return {
        pasted: false,
        reason: this.disposed ? "disposed" : "readonly",
        blockedUrls: 0,
        blockedExternalImages: 0,
        truncated: false,
      };
    }

    const imageFiles = (input.files ?? []).filter((f) =>
      f.type.toLowerCase().startsWith("image/"),
    );
    if (imageFiles.length > 0 && this.pasteImageHooks.size > 0) {
      for (const hook of this.pasteImageHooks) {
        const handled = await hook({
          files: imageFiles,
          selection: this.currentSelection,
          session: this,
        });
        if (handled) {
          return {
            pasted: true,
            blockedUrls: 0,
            blockedExternalImages: 0,
            truncated: false,
          };
        }
      }
    }

    const slice: WordClipboardSlice | null = input.html
      ? parseSanitizedWordClipboardHtml(input.html)
      : input.text
        ? parsePlainTextToWordClipboard(input.text)
        : null;

    if (!slice || slice.paragraphs.length === 0) {
      return {
        pasted: false,
        reason: "empty_clipboard",
        blockedUrls: slice?.blockedUrls ?? 0,
        blockedExternalImages: slice?.blockedExternalImages ?? 0,
        truncated: slice?.truncated ?? false,
      };
    }

    const target = this.resolvePasteTarget();
    if (!target) {
      return {
        pasted: false,
        reason: "no_target_paragraph",
        blockedUrls: slice.blockedUrls,
        blockedExternalImages: slice.blockedExternalImages,
        truncated: slice.truncated,
      };
    }

    let finalBlockId = target.blockId;
    let finalOffset = target.offset;

    this.transactLocal(() => {
      const tracking = this.isTrackingChanges();
      let cursorBlockId = target.blockId;
      let cursorOffset = target.offset;

      if (target.deleteLength > 0) {
        const delRes = this.deleteRangeWithResult(
          target.storyId,
          target.blockId,
          target.offset,
          target.deleteLength,
        );
        cursorOffset = delRes.endOffsetAfter;
      }
      if (target.endBlockId) {
        let endOffsetAfterDelete = 0;
        if ((target.endDeleteLength ?? 0) > 0) {
          const endDelRes = this.deleteRangeWithResult(
            target.storyId,
            target.endBlockId,
            0,
            target.endDeleteLength!,
          );
          endOffsetAfterDelete = endDelRes.endOffsetAfter;
        }
        if (tracking) {
          const actor = this.getRevisionActor();
          trackedDeleteParagraphMark(
            this.ydoc,
            target.storyId,
            target.blockId,
            actor,
            { origin: this.localOrigin, trackChanges: true },
          );
          for (const midId of target.intermediateBlockIds ?? []) {
            const midBlk = this.getBlock(target.storyId, midId);
            if (midBlk?.kind === "para") {
              if (midBlk.text.length > 0) {
                this.deleteRangeWithResult(
                  target.storyId,
                  midId,
                  0,
                  midBlk.text.length,
                );
              }
              trackedDeleteParagraphMark(
                this.ydoc,
                target.storyId,
                midId,
                actor,
                { origin: this.localOrigin, trackChanges: true },
              );
            } else if (midBlk?.kind === "table") {
              const rowsMap = midBlk.map.get("rows");
              if (rowsMap instanceof Y.Map) {
                for (const rowId of rowsMap.keys()) {
                  trackedDeleteTableRow(
                    this.ydoc,
                    target.storyId,
                    midId,
                    rowId,
                    actor,
                    { origin: this.localOrigin, trackChanges: true },
                  );
                }
              }
            }
          }
          cursorBlockId = target.endBlockId;
          const endYText = getParagraphYText(
            this.ydoc,
            target.storyId,
            target.endBlockId,
          );
          cursorOffset = endYText
            ? clampUtf16Offset(endYText, endOffsetAfterDelete)
            : 0;
        } else {
          for (const midId of target.intermediateBlockIds ?? []) {
            deleteStoryBlock(
              this.ydoc,
              target.storyId,
              midId,
              this.localOrigin,
            );
          }
          mergeParagraphWithNext(
            this.ydoc,
            target.storyId,
            target.blockId,
            this.localOrigin,
          );
        }
      }

      const first = slice.paragraphs[0];
      const pasteInsertOpts = input.html
        ? ({ exactAttrs: true } as const)
        : undefined;

      if (slice.paragraphs.length === 1) {
        for (const run of first.runs) {
          cursorOffset = this.insertText(
            target.storyId,
            cursorBlockId,
            cursorOffset,
            run.text,
            run.props,
            pasteInsertOpts,
          );
        }
        if (first.props) {
          this.setParagraphProps(target.storyId, cursorBlockId, first.props);
        }
        if (first.listKind) {
          this.toggleList(
            target.storyId,
            cursorBlockId,
            first.listKind,
            first.listLevel ?? 0,
          );
        }
        finalBlockId = cursorBlockId;
        finalOffset = cursorOffset;
        return;
      }

      // Multi-paragraph paste: split target paragraph, append first slice runs
      // onto left paragraph, insert middle paragraphs, prepend last slice runs
      // onto the split right paragraph.
      const split = this.splitParagraph(
        target.storyId,
        cursorBlockId,
        cursorOffset,
      );

      for (const run of first.runs) {
        cursorOffset = this.insertText(
          target.storyId,
          split.leftBlockId,
          cursorOffset,
          run.text,
          run.props,
          pasteInsertOpts,
        );
      }
      if (first.props) {
        this.setParagraphProps(target.storyId, split.leftBlockId, first.props);
      }
      if (first.listKind) {
        this.toggleList(
          target.storyId,
          split.leftBlockId,
          first.listKind,
          first.listLevel ?? 0,
        );
      }

      let afterId = split.leftBlockId;
      for (let i = 1; i < slice.paragraphs.length - 1; i++) {
        const para = slice.paragraphs[i];
        const inserted = this.insertParagraph(target.storyId, {
          afterBlockId: afterId,
          props: para.props,
        });
        let offset = 0;
        for (const run of para.runs) {
          offset = this.insertText(
            target.storyId,
            inserted.blockId,
            offset,
            run.text,
            run.props,
            pasteInsertOpts,
          );
        }
        if (para.listKind) {
          this.toggleList(
            target.storyId,
            inserted.blockId,
            para.listKind,
            para.listLevel ?? 0,
          );
        }
        afterId = inserted.blockId;
      }

      const last = slice.paragraphs[slice.paragraphs.length - 1];
      let rightOffset = 0;
      for (const run of last.runs) {
        rightOffset = this.insertText(
          target.storyId,
          split.rightBlockId,
          rightOffset,
          run.text,
          run.props,
          pasteInsertOpts,
        );
      }
      if (last.props) {
        this.setParagraphProps(target.storyId, split.rightBlockId, last.props);
      }
      if (last.listKind) {
        this.toggleList(
          target.storyId,
          split.rightBlockId,
          last.listKind,
          last.listLevel ?? 0,
        );
      }

      finalBlockId = split.rightBlockId;
      finalOffset = rightOffset;
    });

    this.setSelection({
      kind: "text",
      storyId: target.storyId,
      anchor: { blockId: finalBlockId, offset: finalOffset },
      focus: { blockId: finalBlockId, offset: finalOffset },
    });

    return {
      pasted: true,
      blockedUrls: slice.blockedUrls,
      blockedExternalImages: slice.blockedExternalImages,
      truncated: slice.truncated,
    };
  }

  private resolvePasteTarget(): {
    storyId: string;
    blockId: string;
    offset: number;
    deleteLength: number;
    endBlockId?: string;
    endDeleteLength?: number;
    intermediateBlockIds?: readonly string[];
  } | null {
    const sel = this.currentSelection;
    if (sel?.kind === "text") {
      const { start, end } = normalizeTextSelectionOrder(
        this.ydoc,
        sel as TextDocTextSelection,
      );
      const startYText = getParagraphYText(
        this.ydoc,
        sel.storyId,
        start.blockId,
      );
      if (!startYText) return null;
      const s = clampUtf16Offset(startYText, start.offset);

      if (!isCollapsedWordSelection(sel) && start.blockId === end.blockId) {
        const e = clampUtf16Offset(startYText, end.offset);
        return {
          storyId: sel.storyId,
          blockId: start.blockId,
          offset: s,
          deleteLength: Math.max(0, e - s),
        };
      }

      if (start.blockId !== end.blockId) {
        const blocks = listOrderedStoryBlocks(this.ydoc, sel.storyId);
        const startIdx = blocks.findIndex((b) => b.blockId === start.blockId);
        const endIdx = blocks.findIndex((b) => b.blockId === end.blockId);
        const endYText = getParagraphYText(this.ydoc, sel.storyId, end.blockId);
        if (startIdx !== -1 && endIdx > startIdx && endYText) {
          const e = clampUtf16Offset(endYText, end.offset);
          return {
            storyId: sel.storyId,
            blockId: start.blockId,
            offset: s,
            deleteLength: Math.max(0, startYText.length - s),
            endBlockId: end.blockId,
            endDeleteLength: e,
            intermediateBlockIds: blocks
              .slice(startIdx + 1, endIdx)
              .map((b) => b.blockId),
          };
        }
      }

      return {
        storyId: sel.storyId,
        blockId: start.blockId,
        offset: s,
        deleteLength: 0,
      };
    }

    const bodyBlocks = listOrderedStoryBlocks(this.ydoc, BODY_STORY_ID);
    const firstPara = bodyBlocks.find((b) => b.kind === "para");
    if (!firstPara) return null;
    return {
      storyId: BODY_STORY_ID,
      blockId: firstPara.blockId,
      offset: firstPara.text.length,
      deleteLength: 0,
    };
  }

  undo(): boolean {
    if (this.readonlyState) return false;
    this.lastLocalInsertRevId = null;
    this.lastLocalDeleteRevId = null;
    return this.undoController.undo();
  }

  redo(): boolean {
    if (this.readonlyState) return false;
    this.lastLocalInsertRevId = null;
    this.lastLocalDeleteRevId = null;
    return this.undoController.redo();
  }

  canUndo(): boolean {
    return !this.readonlyState && this.undoController.canUndo();
  }

  canRedo(): boolean {
    return !this.readonlyState && this.undoController.canRedo();
  }

  stopUndoCapturing(): void {
    this.undoController.stopCapturing();
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private notify(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  private assertWritable(): void {
    if (this.disposed) {
      throw new Error("TextDocSession is disposed");
    }
    if (this.readonlyState) {
      throw new Error("TextDocSession is readonly");
    }
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.detachRevisionUndoReconciler();
    this.ydoc.off("afterTransaction", this.handleAfterTransaction);
    this.undoController.destroy();
    this.awarenessTracker.dispose();
    this.listeners.clear();
    this.selectionCommitHooks.clear();
    this.pasteImageHooks.clear();
    this.newCommentHooks.clear();
  }
}
