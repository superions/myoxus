// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import type { TextDocSelection } from "./selection";
import { ensureTextDocRoot, getTextDocRoot } from "./story-ops";

export const TEXT_DOC_LOCAL_ORIGIN = "text-doc:local";
export const TEXT_DOC_COMMENT_ANCHOR_ORIGIN = "text-doc:comment-anchor";
export const TEXT_DOC_REVISION_RECONCILE_ORIGIN = "text-doc:revision-reconcile";
export const TEXT_DOC_SETTINGS_ORIGIN = "text-doc:settings";

export interface TextDocUndoOptions {
  readonly localOrigin?: unknown;
  readonly extraTrackedOrigins?: readonly unknown[];
  readonly captureTimeoutMs?: number;
  readonly ensureRoot?: boolean;
  readonly getSelection?: () => TextDocSelection | null;
  readonly onRestoreSelection?: (selection: TextDocSelection | null) => void;
}

interface StackItemMeta {
  selection?: TextDocSelection | null;
}

/**
 * Per-user `Y.UndoManager` scoped strictly to `stories`, `objects`, and `meta`,
 * explicitly excluding `revisions` so collaborative Undo/Redo never rewrites
 * shared revision metadata.
 */
export class TextDocUndoController {
  readonly trackedOrigins: Set<unknown>;
  private readonly listeners = new Set<() => void>();
  private manager: Y.UndoManager | null = null;
  private disposed = false;

  private readonly handleDocAfterTransaction = () => {
    if (this.disposed || this.manager) return;
    if (this.tryAttach()) {
      this.emitChange();
    }
  };

  private readonly handleStackAdded = (event: {
    stackItem: { meta: Map<unknown, unknown> };
    type: "undo" | "redo";
  }) => {
    if (this.disposed) return;
    if (event.type === "undo" && this.options.getSelection) {
      const meta: StackItemMeta = {
        selection: this.options.getSelection(),
      };
      event.stackItem.meta.set(this, meta);
    }
    this.emitChange();
  };

  private readonly handleStackPopped = (event: {
    stackItem: { meta: Map<unknown, unknown> };
    type: "undo" | "redo";
  }) => {
    if (this.disposed) return;
    const saved = event.stackItem.meta.get(this) as StackItemMeta | undefined;
    if (saved && "selection" in saved && this.options.onRestoreSelection) {
      this.options.onRestoreSelection(saved.selection ?? null);
    }
    this.emitChange();
  };

  private readonly handleStackCleared = () => {
    if (this.disposed) return;
    this.emitChange();
  };

  constructor(
    private readonly ydoc: Y.Doc,
    private readonly options: TextDocUndoOptions = {},
  ) {
    const localOrigin = options.localOrigin ?? TEXT_DOC_LOCAL_ORIGIN;
    if (options.ensureRoot !== false) {
      ensureTextDocRoot(ydoc, "text-doc:init");
    }

    const trackedOrigins = new Set<unknown>([localOrigin]);
    for (const extra of options.extraTrackedOrigins ?? []) {
      trackedOrigins.add(extra);
    }
    // Never track comment-anchor or revision-reconcile origins automatically
    // unless explicitly requested; remote updates (null / sync origin) are
    // likewise excluded.
    this.trackedOrigins = trackedOrigins;

    if (!this.tryAttach()) {
      this.ydoc.on("afterTransaction", this.handleDocAfterTransaction);
    }
  }

  get undoManager(): Y.UndoManager | null {
    return this.manager;
  }

  private tryAttach(): boolean {
    if (this.disposed || this.manager) return this.manager !== null;
    const root = getTextDocRoot(this.ydoc);
    const stories = root?.get("stories");
    const objects = root?.get("objects");
    const meta = root?.get("meta");
    if (
      !(stories instanceof Y.Map) ||
      !(objects instanceof Y.Map) ||
      !(meta instanceof Y.Map)
    ) {
      return false;
    }

    // Intentionally exclude `root.get("revisions")` from Y.UndoManager scope.
    const manager = new Y.UndoManager([stories, objects, meta], {
      trackedOrigins: this.trackedOrigins,
      captureTimeout: this.options.captureTimeoutMs ?? 500,
    });
    manager.on("stack-item-added", this.handleStackAdded);
    manager.on("stack-item-popped", this.handleStackPopped);
    manager.on("stack-cleared", this.handleStackCleared);
    this.manager = manager;
    this.ydoc.off("afterTransaction", this.handleDocAfterTransaction);
    return true;
  }

  private emitChange(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  undo(): boolean {
    if (this.disposed || !this.manager || !this.canUndo()) return false;
    return this.manager.undo() !== null;
  }

  redo(): boolean {
    if (this.disposed || !this.manager || !this.canRedo()) return false;
    return this.manager.redo() !== null;
  }

  canUndo(): boolean {
    return !this.disposed && (this.manager?.canUndo() ?? false);
  }

  canRedo(): boolean {
    return !this.disposed && (this.manager?.canRedo() ?? false);
  }

  stopCapturing(): void {
    if (!this.disposed) {
      this.manager?.stopCapturing();
    }
  }

  clear(clearUndoStack = true, clearRedoStack = true): void {
    if (!this.disposed) {
      this.manager?.clear(clearUndoStack, clearRedoStack);
    }
  }

  onChange(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  destroy(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.ydoc.off("afterTransaction", this.handleDocAfterTransaction);
    if (this.manager) {
      this.manager.off("stack-item-added", this.handleStackAdded);
      this.manager.off("stack-item-popped", this.handleStackPopped);
      this.manager.off("stack-cleared", this.handleStackCleared);
      this.manager.destroy();
      this.manager = null;
    }
    this.listeners.clear();
  }
}
