// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type * as Y from "yjs";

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
  WordDocAwarenessTracker,
  type WordDocRemotePeerSelection,
  type WordDocSelection,
  type WordDocTextSelection,
} from "./selection";
import {
  BODY_STORY_ID,
  clampUtf16Offset,
  clearParagraphRangeFormatting,
  deleteInlineEmbedAtOffset,
  deleteRangeInParagraph,
  deleteStoryBlock,
  ensureWordDocRoot,
  extractParagraphText,
  extractStoryText,
  formatParagraphRange,
  getParagraphYText,
  getStoryBlock,
  getWordDocMeta,
  getWordDocObjects,
  getWordDocRevisions,
  getWordDocRoot,
  getWordDocStories,
  insertBreakInParagraph,
  insertInlineObjectInParagraph,
  insertParagraph,
  type InsertInlineObjectOptions,
  type InsertParagraphOptions,
  type InsertParagraphResult,
  insertTextInParagraph,
  listOrderedStoryBlocks,
  mergeParagraphWithNext,
  type MergeParagraphResult,
  setParagraphMark,
  setParagraphProps,
  splitParagraph,
  type SplitParagraphOptions,
  type SplitParagraphResult,
  toggleParagraphList,
  type WordDocBlock,
  type WordDocCharProps,
  type WordDocInlineObject,
  type WordDocParaProps,
} from "./story-ops";
import { WORD_DOC_LOCAL_ORIGIN, WordDocUndoController } from "./undo";

export interface WordDocSessionOptions {
  readonly localOrigin?: unknown;
  readonly extraTrackedOrigins?: readonly unknown[];
  readonly captureTimeoutMs?: number;
  readonly readonly?: boolean;
  readonly ensureRoot?: boolean;
}

export interface WordDocSelectionCommitEvent {
  readonly selection: WordDocSelection;
  readonly session: WordDocSession;
}

export type WordDocSelectionCommitHook = (
  event: WordDocSelectionCommitEvent,
) => void;

export interface WordDocPasteImageEvent {
  readonly files: readonly File[];
  readonly selection: WordDocSelection | null;
  readonly session: WordDocSession;
}

export type WordDocPasteImageHook = (
  event: WordDocPasteImageEvent,
) => Promise<boolean> | boolean;

export interface WordDocNewCommentEvent {
  readonly selection: WordDocSelection | null;
  readonly quote?: string;
  readonly session: WordDocSession;
}

export type WordDocNewCommentHook = (
  event: WordDocNewCommentEvent,
) => Promise<boolean> | boolean;

export interface WordDocPasteInput {
  readonly html?: string;
  readonly text?: string;
  readonly files?: readonly File[];
}

export interface WordDocPasteResult {
  readonly pasted: boolean;
  readonly reason?: string;
  readonly blockedUrls: number;
  readonly blockedExternalImages: number;
  readonly truncated: boolean;
}

/**
 * Protocol-agnostic collaborative Word document session bound directly to a
 * single `Y.Doc` (`myoxus:word-doc` root) and structural `AwarenessLike`.
 */
export class WordDocSession {
  readonly localOrigin: unknown;
  readonly undoController: WordDocUndoController;
  readonly awarenessTracker: WordDocAwarenessTracker;
  private readonly listeners = new Set<() => void>();
  private readonly selectionCommitHooks = new Set<WordDocSelectionCommitHook>();
  private readonly pasteImageHooks = new Set<WordDocPasteImageHook>();
  private readonly newCommentHooks = new Set<WordDocNewCommentHook>();
  private currentSelection: WordDocSelection | null = null;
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
    options: WordDocSessionOptions = {},
  ) {
    this.localOrigin = options.localOrigin ?? WORD_DOC_LOCAL_ORIGIN;
    this.readonlyState = Boolean(options.readonly);

    if (options.ensureRoot !== false) {
      ensureWordDocRoot(ydoc, "word-doc:init");
    }

    this.undoController = new WordDocUndoController(ydoc, {
      localOrigin: this.localOrigin,
      extraTrackedOrigins: options.extraTrackedOrigins,
      captureTimeoutMs: options.captureTimeoutMs,
      ensureRoot: options.ensureRoot !== false,
      getSelection: () => this.currentSelection,
      onRestoreSelection: (selection) => {
        this.setSelection(selection);
      },
    });

    this.awarenessTracker = new WordDocAwarenessTracker(ydoc, awareness);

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
    return getWordDocRoot(this.ydoc);
  }

  get meta(): Y.Map<unknown> | undefined {
    return getWordDocMeta(this.ydoc);
  }

  get revisions(): Y.Map<unknown> | undefined {
    return getWordDocRevisions(this.ydoc);
  }

  get stories(): Y.Map<unknown> | undefined {
    return getWordDocStories(this.ydoc);
  }

  get objects(): Y.Map<unknown> | undefined {
    return getWordDocObjects(this.ydoc);
  }

  get selection(): WordDocSelection | null {
    return this.currentSelection;
  }

  setSelection(selection: WordDocSelection | null): void {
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
  commitSelection(selection: WordDocSelection): void {
    if (this.disposed) return;
    this.setSelection(selection);
    const committed = this.currentSelection ?? selection;
    for (const hook of this.selectionCommitHooks) {
      hook({ selection: committed, session: this });
    }
  }

  registerSelectionCommitHook(hook: WordDocSelectionCommitHook): () => void {
    this.selectionCommitHooks.add(hook);
    return () => {
      this.selectionCommitHooks.delete(hook);
    };
  }

  registerPasteImageHook(hook: WordDocPasteImageHook): () => void {
    this.pasteImageHooks.add(hook);
    return () => {
      this.pasteImageHooks.delete(hook);
    };
  }

  registerNewCommentHook(hook: WordDocNewCommentHook): () => void {
    this.newCommentHooks.add(hook);
    return () => {
      this.newCommentHooks.delete(hook);
    };
  }

  hasNewCommentHook(): boolean {
    return this.newCommentHooks.size > 0;
  }

  async requestNewComment(quote?: string): Promise<boolean> {
    if (this.disposed || this.newCommentHooks.size === 0) return false;
    const event: WordDocNewCommentEvent = {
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

  getRemoteSelections(): WordDocRemotePeerSelection[] {
    return this.awarenessTracker.getRemoteSelections();
  }

  getOrderedBlocks(storyId: string = BODY_STORY_ID): WordDocBlock[] {
    return listOrderedStoryBlocks(this.ydoc, storyId);
  }

  getBlock(storyId: string, blockId: string): WordDocBlock | undefined {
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

  insertText(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    text: string,
    attrs?: WordDocCharProps,
  ): number {
    this.assertWritable();
    return insertTextInParagraph(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      text,
      attrs,
      this.localOrigin,
    );
  }

  deleteRange(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    length: number,
  ): void {
    this.assertWritable();
    deleteRangeInParagraph(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      length,
      this.localOrigin,
    );
  }

  formatRange(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    length: number,
    attrs: Record<string, unknown>,
  ): void {
    this.assertWritable();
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
    patch: Partial<Record<keyof WordDocParaProps, unknown>>,
  ): void {
    this.assertWritable();
    setParagraphProps(this.ydoc, storyId, blockId, patch, this.localOrigin);
  }

  setParagraphMark(
    storyId: string,
    blockId: string,
    patch: Partial<Record<keyof WordDocCharProps, unknown>>,
  ): void {
    this.assertWritable();
    setParagraphMark(this.ydoc, storyId, blockId, patch, this.localOrigin);
  }

  toggleList(
    storyId: string,
    blockId: string,
    listKind: "bullet" | "decimal" | "none",
    level = 0,
  ): void {
    this.assertWritable();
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
    objectPayload: WordDocInlineObject,
    options: Omit<InsertInlineObjectOptions, "origin"> = {},
  ): string {
    this.assertWritable();
    return insertInlineObjectInParagraph(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      objectPayload,
      { ...options, origin: this.localOrigin },
    );
  }

  insertBreak(
    storyId: string,
    blockId: string,
    utf16Offset: number,
    breakType: "page" | "column",
    attrs?: WordDocCharProps,
  ): number {
    this.assertWritable();
    return insertBreakInParagraph(
      this.ydoc,
      storyId,
      blockId,
      utf16Offset,
      breakType,
      attrs,
      this.localOrigin,
    );
  }

  deleteInlineEmbed(
    storyId: string,
    blockId: string,
    utf16Offset: number,
  ): boolean {
    this.assertWritable();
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
    input: WordDocPasteInput,
  ): Promise<WordDocPasteResult> {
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
      if (target.deleteLength > 0) {
        deleteRangeInParagraph(
          this.ydoc,
          target.storyId,
          target.blockId,
          target.offset,
          target.deleteLength,
          this.localOrigin,
        );
      }
      if (target.endBlockId) {
        if ((target.endDeleteLength ?? 0) > 0) {
          deleteRangeInParagraph(
            this.ydoc,
            target.storyId,
            target.endBlockId,
            0,
            target.endDeleteLength!,
            this.localOrigin,
          );
        }
        for (const midId of target.intermediateBlockIds ?? []) {
          deleteStoryBlock(this.ydoc, target.storyId, midId, this.localOrigin);
        }
        mergeParagraphWithNext(
          this.ydoc,
          target.storyId,
          target.blockId,
          this.localOrigin,
        );
      }

      const first = slice.paragraphs[0];
      let cursorBlockId = target.blockId;
      let cursorOffset = target.offset;

      if (slice.paragraphs.length === 1) {
        for (const run of first.runs) {
          cursorOffset = insertTextInParagraph(
            this.ydoc,
            target.storyId,
            cursorBlockId,
            cursorOffset,
            run.text,
            run.props,
            this.localOrigin,
          );
        }
        if (first.props) {
          setParagraphProps(
            this.ydoc,
            target.storyId,
            cursorBlockId,
            first.props,
            this.localOrigin,
          );
        }
        if (first.listKind) {
          toggleParagraphList(
            this.ydoc,
            target.storyId,
            cursorBlockId,
            first.listKind,
            first.listLevel ?? 0,
            this.localOrigin,
          );
        }
        finalBlockId = cursorBlockId;
        finalOffset = cursorOffset;
        return;
      }

      // Multi-paragraph paste: split target paragraph, append first slice runs
      // onto left paragraph, insert middle paragraphs, prepend last slice runs
      // onto the split right paragraph.
      const split = splitParagraph(
        this.ydoc,
        target.storyId,
        target.blockId,
        target.offset,
        { origin: this.localOrigin },
      );

      for (const run of first.runs) {
        cursorOffset = insertTextInParagraph(
          this.ydoc,
          target.storyId,
          split.leftBlockId,
          cursorOffset,
          run.text,
          run.props,
          this.localOrigin,
        );
      }
      if (first.props) {
        setParagraphProps(
          this.ydoc,
          target.storyId,
          split.leftBlockId,
          first.props,
          this.localOrigin,
        );
      }
      if (first.listKind) {
        toggleParagraphList(
          this.ydoc,
          target.storyId,
          split.leftBlockId,
          first.listKind,
          first.listLevel ?? 0,
          this.localOrigin,
        );
      }

      let afterId = split.leftBlockId;
      for (let i = 1; i < slice.paragraphs.length - 1; i++) {
        const para = slice.paragraphs[i];
        const inserted = insertParagraph(this.ydoc, target.storyId, {
          afterBlockId: afterId,
          props: para.props,
          origin: this.localOrigin,
        });
        let offset = 0;
        for (const run of para.runs) {
          offset = insertTextInParagraph(
            this.ydoc,
            target.storyId,
            inserted.blockId,
            offset,
            run.text,
            run.props,
            this.localOrigin,
          );
        }
        if (para.listKind) {
          toggleParagraphList(
            this.ydoc,
            target.storyId,
            inserted.blockId,
            para.listKind,
            para.listLevel ?? 0,
            this.localOrigin,
          );
        }
        afterId = inserted.blockId;
      }

      const last = slice.paragraphs[slice.paragraphs.length - 1];
      let rightOffset = 0;
      for (const run of last.runs) {
        rightOffset = insertTextInParagraph(
          this.ydoc,
          target.storyId,
          split.rightBlockId,
          rightOffset,
          run.text,
          run.props,
          this.localOrigin,
        );
      }
      if (last.props) {
        setParagraphProps(
          this.ydoc,
          target.storyId,
          split.rightBlockId,
          last.props,
          this.localOrigin,
        );
      }
      if (last.listKind) {
        toggleParagraphList(
          this.ydoc,
          target.storyId,
          split.rightBlockId,
          last.listKind,
          last.listLevel ?? 0,
          this.localOrigin,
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
        sel as WordDocTextSelection,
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
    return this.undoController.undo();
  }

  redo(): boolean {
    if (this.readonlyState) return false;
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
      throw new Error("WordDocSession is disposed");
    }
    if (this.readonlyState) {
      throw new Error("WordDocSession is readonly");
    }
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.ydoc.off("afterTransaction", this.handleAfterTransaction);
    this.undoController.destroy();
    this.awarenessTracker.dispose();
    this.listeners.clear();
    this.selectionCommitHooks.clear();
    this.pasteImageHooks.clear();
    this.newCommentHooks.clear();
  }
}
