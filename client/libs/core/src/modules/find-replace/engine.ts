// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  AttachmentBlockModel,
  BookmarkBlockModel,
  CalloutBlockModel,
  CodeBlockModel,
  ConnectorElementModel,
  FrameBlockModel,
  GroupElementModel,
  ImageBlockModel,
  ListBlockModel,
  NoteBlockModel,
  ParagraphBlockModel,
  ShapeElementModel,
  TableBlockModel,
  TextElementModel,
} from "@virgultum/core/models";
import type { SurfaceBlockModel } from "@virgultum/core/runtime/gfx";
import type { BlockModel, Store } from "@virgultum/core/store";
import type * as Y from "yjs";

import {
  type PageContent,
  type PageLine,
  readPageContent,
} from "../../editor/virgultum/doc-editor/plain-page-model";
import {
  type FindMatch,
  type FindMode,
  type FindOptions,
  type FindResult,
  type FindSegment,
  type FindSegmentModeScope,
  type FindSelectionScope,
  MAX_FIND_MATCHES,
} from "./types";

const INLINE_OBJECT_SENTINEL_KEYS = [
  "reference",
  "documentField",
  "mention",
  "footnote",
  "annotation",
  "latex",
] as const;

const EXCLUDED_FLAVOURS = new Set([
  "myoxus:database",
  "myoxus:mermaid",
  "myoxus:bpmn",
  "myoxus:latex",
  "myoxus:embed-synced-doc",
  "myoxus:embed-linked-doc",
]);

const UNICODE_WORD_CHAR = /[\p{L}\p{N}_]/u;

export interface SearchableTextRun {
  /** UTF-16 offset in the owning Y.Text or string property. */
  readonly start: number;
  readonly text: string;
}

function hasInlineSentinelAttribute(
  attributes: Record<string, unknown> | undefined,
): boolean {
  if (!attributes) return false;
  for (const key of INLINE_OBJECT_SENTINEL_KEYS) {
    if (Object.hasOwn(attributes, key) && attributes[key] !== undefined) {
      return true;
    }
  }
  return false;
}

/**
 * Split a Y.Text delta into contiguous searchable plain-text runs, omitting
 * sentinel runs carrying inline objects so matches never span across or
 * overwrite references, fields, mentions, footnotes, annotations, or inline LaTeX.
 */
export function extractSearchableRuns(yText: Y.Text): SearchableTextRun[] {
  const delta = yText.toDelta() as Array<{
    insert: unknown;
    attributes?: Record<string, unknown>;
  }>;
  const runs: SearchableTextRun[] = [];
  let offset = 0;
  let currentStart: number | null = null;
  let currentText = "";

  const flush = () => {
    if (currentStart !== null && currentText.length > 0) {
      runs.push({ start: currentStart, text: currentText });
    }
    currentStart = null;
    currentText = "";
  };

  for (const op of delta) {
    if (typeof op.insert !== "string") {
      flush();
      offset += 1;
      continue;
    }
    if (hasInlineSentinelAttribute(op.attributes)) {
      flush();
      offset += op.insert.length;
      continue;
    }
    if (currentStart === null) {
      currentStart = offset;
    }
    currentText += op.insert;
    offset += op.insert.length;
  }

  flush();
  return runs;
}

interface ParsedRect {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
}

function parseXywh(xywh: unknown): ParsedRect | null {
  if (
    Array.isArray(xywh) &&
    xywh.length >= 4 &&
    xywh.every((n) => typeof n === "number" && Number.isFinite(n))
  ) {
    return { x: xywh[0], y: xywh[1], w: xywh[2], h: xywh[3] };
  }
  if (typeof xywh !== "string") return null;
  try {
    const parsed = JSON.parse(xywh) as unknown;
    if (
      Array.isArray(parsed) &&
      parsed.length >= 4 &&
      parsed.every((n) => typeof n === "number" && Number.isFinite(n))
    ) {
      return { x: parsed[0], y: parsed[1], w: parsed[2], h: parsed[3] };
    }
  } catch {
    return null;
  }
  return null;
}

function isNonZeroRect(rect: ParsedRect | null): rect is ParsedRect {
  return Boolean(
    rect && (rect.w > 0 || rect.h > 0 || rect.x !== 0 || rect.y !== 0),
  );
}

function rectContainsCenter(outer: ParsedRect, inner: ParsedRect): boolean {
  const cx = inner.x + inner.w / 2;
  const cy = inner.y + inner.h / 2;
  return (
    cx >= outer.x &&
    cx <= outer.x + outer.w &&
    cy >= outer.y &&
    cy <= outer.y + outer.h
  );
}

function sortedTableIds(
  records: Record<string, { order: string }> | undefined,
): string[] {
  if (!records) return [];
  return Object.entries(records)
    .sort(([, a], [, b]) => {
      if (a.order < b.order) return -1;
      if (a.order > b.order) return 1;
      return 0;
    })
    .map(([id]) => id);
}

function isProtectedBlock(model: BlockModel): boolean {
  const props = (model as { props?: { textProtection?: string } }).props;
  return props?.textProtection === "fixed";
}

function findOwningNote(
  store: Store,
  model: BlockModel,
): NoteBlockModel | null {
  let cursor: BlockModel | null = model;
  while (cursor) {
    if (cursor.flavour === "myoxus:note") {
      return cursor as NoteBlockModel;
    }
    cursor = store.getParent(cursor.id);
  }
  return null;
}

function noteModeScope(note: NoteBlockModel | null): FindSegmentModeScope {
  if (!note) return "page";
  const displayMode = note.props.displayMode;
  if (displayMode === "doc") return "page";
  if (displayMode === "edgeless") return "edgeless";
  return "both";
}

function pushTableSegments(
  segments: FindSegment[],
  model: TableBlockModel,
  modeScope: FindSegmentModeScope,
  meta?: {
    noteId?: string;
    frameId?: string;
    xywh?: string;
    inEdgeless?: boolean;
  },
) {
  const rowIds = sortedTableIds(model.props.rows);
  const colIds = sortedTableIds(model.props.columns);
  const cells = model.props.cells ?? {};
  for (const rowId of rowIds) {
    for (const columnId of colIds) {
      const yText = cells[`${rowId}:${columnId}`]?.text?.yText;
      if (!yText) continue;
      segments.push({
        id: `cell:${model.id}:${rowId}:${columnId}`,
        storage: "ytext",
        targetKind: meta?.inEdgeless
          ? "edgeless-note-block"
          : "page-table-cell",
        blockId: model.id,
        noteId: meta?.noteId,
        frameId: meta?.frameId,
        cellKey: { rowId, columnId },
        propName: "text",
        yText,
        getText: () => yText.toString(),
        modeScope,
        isTitle: false,
        protected: false,
        xywh: meta?.xywh,
      });
    }
  }
}

function pushCodeSegments(
  segments: FindSegment[],
  model: CodeBlockModel,
  modeScope: FindSegmentModeScope,
  meta?: {
    noteId?: string;
    frameId?: string;
    xywh?: string;
    inEdgeless?: boolean;
  },
) {
  const yText = model.props.text?.yText;
  if (yText) {
    segments.push({
      id: `code:${model.id}`,
      storage: "ytext",
      targetKind: meta?.inEdgeless ? "edgeless-note-block" : "page-code",
      blockId: model.id,
      noteId: meta?.noteId,
      frameId: meta?.frameId,
      propName: "text",
      yText,
      getText: () => yText.toString(),
      modeScope,
      isTitle: false,
      protected: isProtectedBlock(model),
      xywh: meta?.xywh,
    });
  }
  pushCaptionSegment(segments, model, modeScope, meta);
}

function pushCaptionSegment(
  segments: FindSegment[],
  model:
    | CodeBlockModel
    | ImageBlockModel
    | AttachmentBlockModel
    | BookmarkBlockModel,
  modeScope: FindSegmentModeScope,
  meta?: { noteId?: string; frameId?: string; xywh?: string },
) {
  const readCaption = () => {
    const raw = (model.props as { caption?: unknown }).caption;
    return typeof raw === "string" ? raw : "";
  };
  if (readCaption().length === 0) return;
  segments.push({
    id: `caption:${model.id}`,
    storage: "string-prop",
    targetKind: "page-caption",
    blockId: model.id,
    noteId: meta?.noteId,
    frameId: meta?.frameId,
    propName: "caption",
    getText: readCaption,
    modeScope,
    isTitle: false,
    protected: false,
    xywh: meta?.xywh,
  });
}

function pushLineSegment(
  segments: FindSegment[],
  line: PageLine,
  modeScope: FindSegmentModeScope,
  meta?: {
    noteId?: string;
    frameId?: string;
    xywh?: string;
    inEdgeless?: boolean;
  },
) {
  segments.push({
    id: `text:${line.model.id}`,
    storage: "ytext",
    targetKind: meta?.inEdgeless ? "edgeless-note-block" : "page-text",
    blockId: line.model.id,
    noteId: meta?.noteId,
    frameId: meta?.frameId,
    propName: "text",
    yText: line.text,
    getText: () => line.text.toString(),
    modeScope,
    isTitle: false,
    protected: line.textProtection === "fixed",
    xywh: meta?.xywh,
  });
}

function collectPageSegments(store: Store, isJournal: boolean): FindSegment[] {
  const content: PageContent | null = readPageContent(store);
  if (!content) return [];

  const segments: FindSegment[] = [];
  const titleLine = content.lines[0];
  if (titleLine?.kind === "title" && !isJournal) {
    segments.push({
      id: `title:${titleLine.model.id}`,
      storage: "ytext",
      targetKind: "page-title",
      blockId: titleLine.model.id,
      propName: "title",
      yText: titleLine.text,
      getText: () => titleLine.text.toString(),
      modeScope: "page",
      isTitle: true,
      protected: false,
    });
  }

  for (const item of content.order) {
    if (EXCLUDED_FLAVOURS.has(item.model.flavour)) continue;
    const owningNote = findOwningNote(store, item.model);
    const scope = noteModeScope(owningNote);
    const noteId = owningNote?.id;

    switch (item.kind) {
      case "text":
      case "quote":
      case "bulleted":
      case "numbered":
      case "todo":
        pushLineSegment(segments, item, scope, { noteId });
        break;
      case "table":
        pushTableSegments(segments, item.model, scope, { noteId });
        break;
      case "code":
        pushCodeSegments(segments, item.model, scope, { noteId });
        break;
      case "image":
      case "attachment":
      case "bookmark":
        pushCaptionSegment(segments, item.model, scope, { noteId });
        break;
      default:
        break;
    }
  }

  return segments;
}

/**
 * Walk blocks inside a Note or EdgelessText container for Edgeless-mode
 * search, preserving document order inside the container.
 */
function collectNoteChildSegments(
  parent: BlockModel,
  modeScope: FindSegmentModeScope,
  targetKind: "edgeless-note-block" | "edgeless-text",
  meta: { noteId?: string; frameId?: string; xywh?: string },
  out: FindSegment[],
  seen: Set<string>,
) {
  for (const child of parent.children) {
    if (seen.has(child.id)) continue;
    seen.add(child.id);
    if (EXCLUDED_FLAVOURS.has(child.flavour)) continue;

    if (
      child.flavour === "myoxus:paragraph" ||
      child.flavour === "myoxus:list"
    ) {
      const m = child as ParagraphBlockModel | ListBlockModel;
      const yText = m.text?.yText;
      if (yText) {
        out.push({
          id: `${targetKind}:${m.id}`,
          storage: "ytext",
          targetKind,
          blockId: m.id,
          noteId: meta.noteId,
          frameId: meta.frameId,
          propName: "text",
          yText,
          getText: () => yText.toString(),
          modeScope,
          isTitle: false,
          protected: m.props.textProtection === "fixed",
          xywh: meta.xywh,
        });
      }
      collectNoteChildSegments(child, modeScope, targetKind, meta, out, seen);
      continue;
    }

    if (child.flavour === "myoxus:callout") {
      const m = child as CalloutBlockModel;
      const yText = m.props.text?.yText;
      if (yText && (m.props.text.length || !m.children.length)) {
        out.push({
          id: `${targetKind}:${m.id}`,
          storage: "ytext",
          targetKind,
          blockId: m.id,
          noteId: meta.noteId,
          frameId: meta.frameId,
          propName: "text",
          yText,
          getText: () => yText.toString(),
          modeScope,
          isTitle: false,
          protected: m.props.textProtection === "fixed",
          xywh: meta.xywh,
        });
      }
      collectNoteChildSegments(child, modeScope, targetKind, meta, out, seen);
      continue;
    }

    if (child.flavour === "myoxus:table") {
      pushTableSegments(out, child as TableBlockModel, modeScope, {
        ...meta,
        inEdgeless: true,
      });
      continue;
    }

    if (child.flavour === "myoxus:code") {
      pushCodeSegments(out, child as CodeBlockModel, modeScope, {
        ...meta,
        inEdgeless: true,
      });
      continue;
    }

    if (
      child.flavour === "myoxus:image" ||
      child.flavour === "myoxus:attachment" ||
      child.flavour === "myoxus:bookmark"
    ) {
      pushCaptionSegment(
        out,
        child as ImageBlockModel | AttachmentBlockModel | BookmarkBlockModel,
        modeScope,
        meta,
      );
      continue;
    }

    if (child.flavour === "myoxus:footnote-definition") {
      collectNoteChildSegments(child, modeScope, targetKind, meta, out, seen);
      continue;
    }

    if (child.children.length > 0) {
      collectNoteChildSegments(child, modeScope, targetKind, meta, out, seen);
    }
  }
}

interface SpatialEntry {
  readonly frameId?: string;
  readonly isFrameTitle?: boolean;
  readonly rect: ParsedRect | null;
  readonly insertionOrder: number;
  readonly segments: FindSegment[];
}

function findContainingFrameId(
  rect: ParsedRect | null,
  frames: ReadonlyArray<{ id: string; rect: ParsedRect; area: number }>,
  excludeFrameId?: string,
): string | undefined {
  if (!rect) return undefined;
  let winner: { id: string; area: number } | null = null;
  for (const frame of frames) {
    if (frame.id === excludeFrameId) continue;
    if (!rectContainsCenter(frame.rect, rect)) continue;
    if (!winner || frame.area < winner.area) {
      winner = { id: frame.id, area: frame.area };
    }
  }
  return winner?.id;
}

function isYText(value: unknown): value is Y.Text {
  return (
    Boolean(value) &&
    typeof value === "object" &&
    typeof (value as Y.Text).toDelta === "function" &&
    typeof (value as Y.Text).insert === "function" &&
    typeof (value as Y.Text).delete === "function"
  );
}

function collectSurfaceElementSegments(
  surface: SurfaceBlockModel,
  frames: ReadonlyArray<{ id: string; rect: ParsedRect; area: number }>,
  entries: SpatialEntry[],
  nextOrder: () => number,
) {
  const seenIds = new Set<string>();

  const pushElement = (
    id: string,
    type: string,
    yText: Y.Text | undefined,
    xywh: unknown,
  ) => {
    if (!isYText(yText)) return;
    if (seenIds.has(id)) return;
    seenIds.add(id);

    const rect = parseXywh(xywh);
    const frameId = findContainingFrameId(rect, frames);
    const isGroup = type === "group";
    entries.push({
      frameId,
      rect,
      insertionOrder: nextOrder(),
      segments: [
        {
          id: `el:${id}:${isGroup ? "title" : "text"}`,
          storage: "ytext",
          targetKind: isGroup
            ? "edgeless-group-title"
            : "edgeless-element-text",
          elementId: id,
          frameId,
          propName: isGroup ? "title" : "text",
          yText,
          getText: () => yText.toString(),
          modeScope: "edgeless",
          isTitle: false,
          protected: false,
          xywh: typeof xywh === "string" ? xywh : undefined,
        },
      ],
    });
  };

  const rawElements = surface.elements?.getValue?.();

  const resolveElementXywh = (id: string, modelXywh: unknown): unknown => {
    const parsed = parseXywh(modelXywh);
    if (isNonZeroRect(parsed)) return modelXywh;
    const rawXywh = rawElements?.get(id)?.get("xywh");
    if (isNonZeroRect(parseXywh(rawXywh))) return rawXywh;
    return modelXywh;
  };

  for (const el of surface.elementModels) {
    const type = el.type;
    if (type === "text") {
      const m = el as TextElementModel;
      pushElement(m.id, type, m.text, resolveElementXywh(m.id, m.xywh));
    } else if (type === "shape") {
      const m = el as ShapeElementModel;
      pushElement(m.id, type, m.text, resolveElementXywh(m.id, m.xywh));
    } else if (type === "connector") {
      const m = el as ConnectorElementModel;
      pushElement(
        m.id,
        type,
        m.text,
        resolveElementXywh(m.id, m.labelXYWH ?? m.xywh),
      );
    } else if (type === "group") {
      const m = el as GroupElementModel;
      pushElement(m.id, type, m.title, resolveElementXywh(m.id, m.xywh));
    }
  }

  // Fallback for unhydrated stores (e.g. pure Yjs/Store unit tests without surface mount).
  if (rawElements) {
    for (const [id, raw] of rawElements.entries()) {
      if (seenIds.has(id)) continue;
      const type = raw.get("type");
      if (typeof type !== "string") continue;
      const xywh = raw.get("xywh");
      if (type === "text" || type === "shape" || type === "connector") {
        const text = raw.get("text");
        if (isYText(text)) {
          pushElement(id, type, text, xywh);
        }
      } else if (type === "group") {
        const title = raw.get("title");
        if (isYText(title)) {
          pushElement(id, type, title, xywh);
        }
      }
    }
  }
}

function compareRects(a: ParsedRect | null, b: ParsedRect | null): number {
  if (!a && !b) return 0;
  if (!a) return 1;
  if (!b) return -1;
  if (a.y !== b.y) return a.y - b.y;
  return a.x - b.x;
}

function collectEdgelessSegments(store: Store): FindSegment[] {
  const root = store.root;
  if (!root) return [];

  const surface = root.children.find(
    (child) => child.flavour === "myoxus:surface",
  ) as SurfaceBlockModel | undefined;

  const frameModels: FrameBlockModel[] = [];
  const collectFrames = (parent: BlockModel) => {
    for (const child of parent.children) {
      if (child.flavour === "myoxus:frame") {
        frameModels.push(child as FrameBlockModel);
      }
    }
  };
  collectFrames(root);
  if (surface) collectFrames(surface);

  const frames: Array<{ id: string; rect: ParsedRect; area: number }> = [];
  const frameRectMap = new Map<string, ParsedRect>();
  for (const frame of frameModels) {
    const rect = parseXywh(frame.props.xywh);
    if (rect) {
      frames.push({ id: frame.id, rect, area: rect.w * rect.h });
      frameRectMap.set(frame.id, rect);
    }
  }

  let orderCounter = 0;
  const nextOrder = () => orderCounter++;
  const entries: SpatialEntry[] = [];

  for (const frame of frameModels) {
    const rect = parseXywh(frame.props.xywh);
    const yText = frame.props.title?.yText;
    if (yText) {
      entries.push({
        frameId: frame.id,
        isFrameTitle: true,
        rect,
        insertionOrder: nextOrder(),
        segments: [
          {
            id: `frame:${frame.id}`,
            storage: "ytext",
            targetKind: "edgeless-frame-title",
            blockId: frame.id,
            frameId: frame.id,
            propName: "title",
            yText,
            getText: () => yText.toString(),
            modeScope: "edgeless",
            isTitle: false,
            protected: false,
            xywh: frame.props.xywh,
          },
        ],
      });
    }
  }

  if (surface) {
    collectSurfaceElementSegments(surface, frames, entries, nextOrder);

    for (const child of surface.children) {
      if (child.flavour !== "myoxus:edgeless-text") continue;
      const xywh = (child as { props?: { xywh?: string } }).props?.xywh;
      const rect = parseXywh(xywh);
      const frameId = findContainingFrameId(rect, frames);
      const childSegments: FindSegment[] = [];
      collectNoteChildSegments(
        child,
        "edgeless",
        "edgeless-text",
        { frameId, xywh },
        childSegments,
        new Set<string>(),
      );
      if (childSegments.length > 0) {
        entries.push({
          frameId,
          rect,
          insertionOrder: nextOrder(),
          segments: childSegments,
        });
      }
    }
  }

  for (const child of root.children) {
    if (child.flavour !== "myoxus:note") continue;
    const note = child as NoteBlockModel;
    if (note.props.displayMode === "doc") continue;
    const modeScope: FindSegmentModeScope =
      note.props.displayMode === "edgeless" ? "edgeless" : "both";
    const xywh = note.props.xywh;
    const rect = parseXywh(xywh);
    const frameId = findContainingFrameId(rect, frames);
    const noteSegments: FindSegment[] = [];
    collectNoteChildSegments(
      note,
      modeScope,
      "edgeless-note-block",
      { noteId: note.id, frameId, xywh },
      noteSegments,
      new Set<string>(),
    );
    if (noteSegments.length > 0) {
      entries.push({
        frameId,
        rect,
        insertionOrder: nextOrder(),
        segments: noteSegments,
      });
    }
  }

  // Group by containing Frame (sorted by Frame rect), then top-to-bottom / left-to-right.
  entries.sort((a, b) => {
    const aGroupRect = a.frameId
      ? (frameRectMap.get(a.frameId) ?? a.rect)
      : a.rect;
    const bGroupRect = b.frameId
      ? (frameRectMap.get(b.frameId) ?? b.rect)
      : b.rect;

    if (a.frameId !== b.frameId) {
      const groupCmp = compareRects(aGroupRect, bGroupRect);
      if (groupCmp !== 0) return groupCmp;
      if (a.frameId && !b.frameId) return -1;
      if (!a.frameId && b.frameId) return 1;
    } else if (a.frameId) {
      if (a.isFrameTitle && !b.isFrameTitle) return -1;
      if (!a.isFrameTitle && b.isFrameTitle) return 1;
    }

    const rectCmp = compareRects(a.rect, b.rect);
    if (rectCmp !== 0) return rectCmp;
    return a.insertionOrder - b.insertionOrder;
  });

  return entries.flatMap((entry) => entry.segments);
}

export function collectSearchableSegments(
  store: Store,
  mode: FindMode,
  options?: { isJournal?: boolean },
): {
  readonly activeSegments: readonly FindSegment[];
  readonly otherModeSegments: readonly FindSegment[];
} {
  const isJournal = Boolean(options?.isJournal);
  const pageSegments = collectPageSegments(store, isJournal);
  const edgelessSegments = collectEdgelessSegments(store);

  if (mode === "page") {
    return {
      activeSegments: pageSegments,
      otherModeSegments: edgelessSegments.filter(
        (segment) => segment.modeScope === "edgeless",
      ),
    };
  }

  return {
    activeSegments: edgelessSegments,
    otherModeSegments: pageSegments.filter(
      (segment) => segment.modeScope === "page",
    ),
  };
}

function escapeRegExp(literal: string): string {
  return literal.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function passesWholeWordBoundary(
  runText: string,
  matchStart: number,
  matchEnd: number,
): boolean {
  if (matchStart >= matchEnd) return false;
  const firstCodePoint = runText.codePointAt(matchStart);
  const firstChar =
    firstCodePoint !== undefined ? String.fromCodePoint(firstCodePoint) : "";
  const lastChar = Array.from(runText.slice(matchStart, matchEnd)).at(-1) ?? "";
  if (UNICODE_WORD_CHAR.test(firstChar) && matchStart > 0) {
    const prev = Array.from(runText.slice(0, matchStart)).at(-1) ?? "";
    if (UNICODE_WORD_CHAR.test(prev)) return false;
  }
  if (UNICODE_WORD_CHAR.test(lastChar) && matchEnd < runText.length) {
    const nextCodePoint = runText.codePointAt(matchEnd);
    const next =
      nextCodePoint !== undefined ? String.fromCodePoint(nextCodePoint) : "";
    if (UNICODE_WORD_CHAR.test(next)) return false;
  }
  return true;
}

function compileMatcher(
  query: string,
  options: Pick<FindOptions, "matchCase" | "useRegex">,
): { regex: RegExp; error: null } | { regex: null; error: string } {
  const flags = options.matchCase ? "gu" : "giu";
  if (!options.useRegex) {
    return { regex: new RegExp(escapeRegExp(query), flags), error: null };
  }
  try {
    return { regex: new RegExp(query, flags), error: null };
  } catch (error) {
    return {
      regex: null,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

function matchesSelectionScope(
  segment: FindSegment,
  matchStart: number,
  matchEnd: number,
  mode: FindMode,
  scope: FindSelectionScope | null | undefined,
): boolean {
  if (!scope) return true;
  if (mode === "page") {
    if (scope.pageTextRange) {
      const range = scope.pageTextRange;
      if (segment.blockId !== range.blockId) return false;
      if (range.cellKey) {
        if (
          segment.cellKey?.rowId !== range.cellKey.rowId ||
          segment.cellKey?.columnId !== range.cellKey.columnId
        ) {
          return false;
        }
      } else if (segment.cellKey) {
        return false;
      }
      return matchStart >= range.start && matchEnd <= range.end;
    }
    if (scope.pageBlockIds && scope.pageBlockIds.size > 0) {
      return Boolean(
        segment.blockId && scope.pageBlockIds.has(segment.blockId),
      );
    }
    return true;
  }

  if (scope.edgelessIds && scope.edgelessIds.size > 0) {
    return Boolean(
      (segment.elementId && scope.edgelessIds.has(segment.elementId)) ||
      (segment.blockId && scope.edgelessIds.has(segment.blockId)) ||
      (segment.noteId && scope.edgelessIds.has(segment.noteId)) ||
      (segment.frameId && scope.edgelessIds.has(segment.frameId)),
    );
  }
  return true;
}

function scanSegments(
  segments: readonly FindSegment[],
  regex: RegExp,
  options: Pick<FindOptions, "wholeWord" | "useRegex" | "inSelection">,
  mode: FindMode,
  selectionScope: FindSelectionScope | null | undefined,
  maxMatches: number,
): { matches: FindMatch[]; capped: boolean } {
  const matches: FindMatch[] = [];
  let capped = false;
  const applySelection = Boolean(options.inSelection && selectionScope);

  for (const segment of segments) {
    const runs: SearchableTextRun[] =
      segment.storage === "ytext" && segment.yText
        ? extractSearchableRuns(segment.yText)
        : [{ start: 0, text: segment.getText() }];

    for (const run of runs) {
      if (run.text.length === 0) continue;
      regex.lastIndex = 0;

      while (true) {
        const exec = regex.exec(run.text);
        if (!exec) break;

        const matchedText = exec[0];
        const runStart = exec.index;
        const runEnd = runStart + matchedText.length;

        // Guard zero-length regex matches against infinite loops (stepping by full code point).
        if (matchedText.length === 0) {
          if (regex.lastIndex >= run.text.length) break;
          const cp = run.text.codePointAt(regex.lastIndex) ?? 0;
          regex.lastIndex += cp > 0xffff ? 2 : 1;
          continue;
        }

        if (
          options.wholeWord &&
          !passesWholeWordBoundary(run.text, runStart, runEnd)
        ) {
          continue;
        }

        const start = run.start + runStart;
        const end = run.start + runEnd;

        if (
          applySelection &&
          !matchesSelectionScope(segment, start, end, mode, selectionScope)
        ) {
          continue;
        }

        if (matches.length >= maxMatches) {
          capped = true;
          return { matches, capped };
        }

        matches.push({
          id: `${segment.id}@${start}:${end}`,
          segment,
          start,
          end,
          text: matchedText,
          groups: options.useRegex ? exec.slice(1) : undefined,
          protected: segment.protected,
          isTitle: segment.isTitle,
        });
      }
    }
  }

  return { matches, capped };
}

/**
 * Pure DOM-free Find engine over a live Virgultum Store.
 * Returns active-mode matches plus a cross-mode hit count (and body-hit flag).
 */
export function findMatchesInStore(
  store: Store,
  query: string,
  options: FindOptions,
  context: {
    readonly mode: FindMode;
    readonly isJournal?: boolean;
    readonly selectionScope?: FindSelectionScope | null;
    readonly maxMatches?: number;
  },
): FindResult {
  if (!query) {
    return {
      matches: [],
      capped: false,
      regexError: null,
      otherModeMatchCount: 0,
      otherModeHasBodyMatch: false,
    };
  }

  const compiled = compileMatcher(query, options);
  if (compiled.error !== null) {
    return {
      matches: [],
      capped: false,
      regexError: compiled.error,
      otherModeMatchCount: 0,
      otherModeHasBodyMatch: false,
    };
  }

  const maxMatches = context.maxMatches ?? MAX_FIND_MATCHES;
  const { activeSegments, otherModeSegments } = collectSearchableSegments(
    store,
    context.mode,
    { isJournal: context.isJournal },
  );

  const activeScan = scanSegments(
    activeSegments,
    compiled.regex,
    options,
    context.mode,
    context.selectionScope,
    maxMatches,
  );

  const otherMode: FindMode = context.mode === "page" ? "edgeless" : "page";
  const otherScan = scanSegments(
    otherModeSegments,
    compiled.regex,
    {
      wholeWord: options.wholeWord,
      useRegex: options.useRegex,
      inSelection: false,
    },
    otherMode,
    null,
    maxMatches,
  );

  return {
    matches: activeScan.matches,
    capped: activeScan.capped,
    regexError: null,
    otherModeMatchCount: otherScan.matches.length,
    otherModeHasBodyMatch: otherScan.matches.some((m) => !m.isTitle),
  };
}
