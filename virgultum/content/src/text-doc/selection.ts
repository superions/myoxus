// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import {
  BODY_STORY_ID,
  clampUtf16Offset,
  getParagraphYText,
  listOrderedStoryBlocks,
} from "./story-ops";

/**
 * Structural subset of `y-protocols/awareness` `Awareness` so
 * `@virgultum/content` stays free of a direct `y-protocols` dependency.
 */
export interface AwarenessLike {
  readonly clientID: number;
  getLocalState(): Record<string, unknown> | null;
  setLocalStateField(field: string, value: unknown): void;
  getStates(): Map<number, Record<string, unknown>>;
  on(event: "change", handler: () => void): void;
  off(event: "change", handler: () => void): void;
}

export interface TextDocAwarenessUser {
  readonly name: string;
  readonly id?: string;
}

export interface TextDocTextPoint {
  readonly blockId: string;
  readonly offset: number;
  readonly relPos?: Record<string, unknown>;
}

/** Tier 1 selection: collapsed caret or range spanning one or more blocks. */
export interface TextDocTextSelection {
  readonly kind: "text";
  readonly storyId: string;
  readonly anchor: TextDocTextPoint;
  readonly focus: TextDocTextPoint;
}

/** Tier 2a selection: atomic inline object (image, graphic, shape, equation, field). */
export interface TextDocObjectSelection {
  readonly kind: "object";
  readonly storyId: string;
  readonly blockId: string;
  readonly objId: string;
  readonly offset: number;
}

/** Tier 2b selection: rectangular range of table cells. */
export interface TextDocTableCellsSelection {
  readonly kind: "tableCells";
  readonly storyId: string;
  readonly tableBlockId: string;
  readonly startRowId: string;
  readonly startColId: string;
  readonly endRowId: string;
  readonly endColId: string;
}

export type TextDocSelection =
  TextDocTextSelection | TextDocObjectSelection | TextDocTableCellsSelection;

export interface TextDocSerializedSelection {
  readonly kind: "text" | "object" | "tableCells";
  readonly storyId: string;
  readonly anchor?: {
    readonly blockId: string;
    readonly relPos: Record<string, unknown>;
  };
  readonly focus?: {
    readonly blockId: string;
    readonly relPos: Record<string, unknown>;
  };
  readonly blockId?: string;
  readonly objId?: string;
  readonly offset?: number;
  readonly tableBlockId?: string;
  readonly startRowId?: string;
  readonly startColId?: string;
  readonly endRowId?: string;
  readonly endColId?: string;
}

export interface TextDocRemotePeerSelection {
  readonly clientId: number;
  readonly user?: TextDocAwarenessUser;
  readonly color?: string;
  readonly selection: TextDocSelection;
}

export function createParagraphRelPos(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
): Record<string, unknown> | null {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return null;
  const clamped = clampUtf16Offset(ytext, utf16Offset);
  const rel = Y.createRelativePositionFromTypeIndex(ytext, clamped);
  return Y.relativePositionToJSON(rel) as Record<string, unknown>;
}

export function resolveParagraphRelPos(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  relPosJson: Record<string, unknown>,
): number | null {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return null;
  try {
    const rel = Y.createRelativePositionFromJSON(relPosJson);
    const abs = Y.createAbsolutePositionFromRelativePosition(rel, ydoc);
    if (!abs || abs.type !== ytext) return null;
    return clampUtf16Offset(ytext, abs.index);
  } catch {
    return null;
  }
}

export function isCollapsedWordSelection(
  selection: TextDocSelection | null | undefined,
): boolean {
  if (!selection || selection.kind !== "text") return false;
  return (
    selection.anchor.blockId === selection.focus.blockId &&
    selection.anchor.offset === selection.focus.offset
  );
}

/**
 * Return `{ start, end }` ordered top-to-bottom within `storyId`.
 */
export function normalizeTextSelectionOrder(
  ydoc: Y.Doc,
  selection: TextDocTextSelection,
): { readonly start: TextDocTextPoint; readonly end: TextDocTextPoint } {
  if (selection.anchor.blockId === selection.focus.blockId) {
    return selection.anchor.offset <= selection.focus.offset
      ? { start: selection.anchor, end: selection.focus }
      : { start: selection.focus, end: selection.anchor };
  }
  const blocks = listOrderedStoryBlocks(ydoc, selection.storyId);
  const anchorIdx = blocks.findIndex(
    (b) => b.blockId === selection.anchor.blockId,
  );
  const focusIdx = blocks.findIndex(
    (b) => b.blockId === selection.focus.blockId,
  );
  if (anchorIdx === -1 || focusIdx === -1 || anchorIdx <= focusIdx) {
    return { start: selection.anchor, end: selection.focus };
  }
  return { start: selection.focus, end: selection.anchor };
}

export function attachRelPosToSelection(
  ydoc: Y.Doc,
  selection: TextDocSelection,
): TextDocSelection {
  if (selection.kind !== "text") return selection;
  const anchorRel =
    createParagraphRelPos(
      ydoc,
      selection.storyId,
      selection.anchor.blockId,
      selection.anchor.offset,
    ) ?? undefined;
  const focusRel =
    createParagraphRelPos(
      ydoc,
      selection.storyId,
      selection.focus.blockId,
      selection.focus.offset,
    ) ?? undefined;
  return {
    ...selection,
    anchor: {
      ...selection.anchor,
      ...(anchorRel ? { relPos: anchorRel } : {}),
    },
    focus: {
      ...selection.focus,
      ...(focusRel ? { relPos: focusRel } : {}),
    },
  };
}

export function serializeWordSelection(
  ydoc: Y.Doc,
  selection: TextDocSelection,
): TextDocSerializedSelection | null {
  if (selection.kind === "text") {
    const anchorRel = createParagraphRelPos(
      ydoc,
      selection.storyId,
      selection.anchor.blockId,
      selection.anchor.offset,
    );
    const focusRel = createParagraphRelPos(
      ydoc,
      selection.storyId,
      selection.focus.blockId,
      selection.focus.offset,
    );
    if (!anchorRel || !focusRel) return null;
    return {
      kind: "text",
      storyId: selection.storyId,
      anchor: { blockId: selection.anchor.blockId, relPos: anchorRel },
      focus: { blockId: selection.focus.blockId, relPos: focusRel },
    };
  }
  if (selection.kind === "object") {
    return {
      kind: "object",
      storyId: selection.storyId,
      blockId: selection.blockId,
      objId: selection.objId,
      offset: selection.offset,
    };
  }
  return {
    kind: "tableCells",
    storyId: selection.storyId,
    tableBlockId: selection.tableBlockId,
    startRowId: selection.startRowId,
    startColId: selection.startColId,
    endRowId: selection.endRowId,
    endColId: selection.endColId,
  };
}

export function deserializeWordSelection(
  ydoc: Y.Doc,
  raw: unknown,
): TextDocSelection | null {
  if (typeof raw !== "object" || raw === null) return null;
  const data = raw as Record<string, unknown>;
  const storyId =
    typeof data.storyId === "string" && data.storyId
      ? data.storyId
      : BODY_STORY_ID;

  if (data.kind === "text") {
    const anchorRaw = data.anchor as Record<string, unknown> | undefined;
    const focusRaw = data.focus as Record<string, unknown> | undefined;
    if (
      !anchorRaw ||
      !focusRaw ||
      typeof anchorRaw.blockId !== "string" ||
      typeof focusRaw.blockId !== "string" ||
      typeof anchorRaw.relPos !== "object" ||
      anchorRaw.relPos === null ||
      typeof focusRaw.relPos !== "object" ||
      focusRaw.relPos === null
    ) {
      return null;
    }
    const anchorOffset = resolveParagraphRelPos(
      ydoc,
      storyId,
      anchorRaw.blockId,
      anchorRaw.relPos as Record<string, unknown>,
    );
    const focusOffset = resolveParagraphRelPos(
      ydoc,
      storyId,
      focusRaw.blockId,
      focusRaw.relPos as Record<string, unknown>,
    );
    if (anchorOffset === null || focusOffset === null) return null;
    return {
      kind: "text",
      storyId,
      anchor: {
        blockId: anchorRaw.blockId,
        offset: anchorOffset,
        relPos: anchorRaw.relPos as Record<string, unknown>,
      },
      focus: {
        blockId: focusRaw.blockId,
        offset: focusOffset,
        relPos: focusRaw.relPos as Record<string, unknown>,
      },
    };
  }

  if (
    data.kind === "object" &&
    typeof data.blockId === "string" &&
    typeof data.objId === "string" &&
    typeof data.offset === "number"
  ) {
    return {
      kind: "object",
      storyId,
      blockId: data.blockId,
      objId: data.objId,
      offset: data.offset,
    };
  }

  if (
    data.kind === "tableCells" &&
    typeof data.tableBlockId === "string" &&
    typeof data.startRowId === "string" &&
    typeof data.startColId === "string" &&
    typeof data.endRowId === "string" &&
    typeof data.endColId === "string"
  ) {
    return {
      kind: "tableCells",
      storyId,
      tableBlockId: data.tableBlockId,
      startRowId: data.startRowId,
      startColId: data.startColId,
      endRowId: data.endRowId,
      endColId: data.endColId,
    };
  }

  return null;
}

export const TEXT_DOC_AWARENESS_FIELD = "textDocSelection";

export class TextDocAwarenessTracker {
  private readonly listeners = new Set<() => void>();
  private disposed = false;

  private readonly handleAwarenessChange = () => {
    if (this.disposed) return;
    for (const listener of this.listeners) {
      listener();
    }
  };

  constructor(
    private readonly ydoc: Y.Doc,
    private readonly awareness?: AwarenessLike,
  ) {
    this.awareness?.on("change", this.handleAwarenessChange);
  }

  publishLocalSelection(selection: TextDocSelection | null): void {
    if (this.disposed || !this.awareness) return;
    const serialized = selection
      ? serializeWordSelection(this.ydoc, selection)
      : null;
    this.awareness.setLocalStateField(TEXT_DOC_AWARENESS_FIELD, serialized);
  }

  getRemoteSelections(): TextDocRemotePeerSelection[] {
    if (!this.awareness) return [];
    const localId = this.awareness.clientID;
    const peers: TextDocRemotePeerSelection[] = [];

    for (const [clientId, state] of this.awareness.getStates()) {
      if (clientId === localId || !state) continue;
      const selection = deserializeWordSelection(
        this.ydoc,
        state[TEXT_DOC_AWARENESS_FIELD],
      );
      if (!selection) continue;

      const rawUser = state.user as Record<string, unknown> | undefined;
      const user =
        rawUser && typeof rawUser.name === "string"
          ? {
              name: rawUser.name,
              ...(typeof rawUser.id === "string" ? { id: rawUser.id } : {}),
            }
          : undefined;
      const color = typeof state.color === "string" ? state.color : undefined;
      peers.push({ clientId, user, color, selection });
    }
    return peers;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.awareness?.off("change", this.handleAwarenessChange);
    this.awareness?.setLocalStateField(TEXT_DOC_AWARENESS_FIELD, null);
    this.listeners.clear();
  }
}
