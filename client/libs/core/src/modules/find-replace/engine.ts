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
  FIND_SNIPPET_PAGE_SIZE,
  type FindGroupKind,
  type FindMatch,
  type FindMatchSnippet,
  type FindMatchSnippetItem,
  type FindMatchSnippetOptions,
  type FindMatchSnippetPage,
  type FindMode,
  type FindOptions,
  type FindResult,
  type FindSegment,
  type FindSegmentGroup,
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

const DEFAULT_SNIPPET_MAX_BEFORE = 28;
const DEFAULT_SNIPPET_MAX_AFTER = 42;
const DEFAULT_SNIPPET_MAX_MATCH = 64;
const MAX_GROUP_LABEL_CHARS = 80;

function extractPlainTextElidingSentinels(
  yText: Y.Text,
  maxChars = MAX_GROUP_LABEL_CHARS,
): string {
  const delta = yText.toDelta() as Array<{
    insert: unknown;
    attributes?: Record<string, unknown>;
  }>;
  let out = "";
  for (const op of delta) {
    if (
      typeof op.insert !== "string" ||
      hasInlineSentinelAttribute(op.attributes)
    ) {
      if (out.length > 0 && !out.endsWith(" ")) {
        out += " ";
      }
      continue;
    }
    out += op.insert;
    if (out.length > maxChars * 2) {
      break;
    }
  }
  const normalized = out.replace(/\s+/gu, " ").trim();
  if (normalized.length <= maxChars) return normalized;
  return `${normalized.slice(0, Math.max(1, maxChars - 1)).trimEnd()}…`;
}

function isInsideFootnoteDefinition(store: Store, model: BlockModel): boolean {
  let cursor: BlockModel | null = store.getParent(model.id);
  while (cursor) {
    if (cursor.flavour === "myoxus:footnote-definition") {
      return true;
    }
    if (cursor.flavour === "myoxus:note" || cursor.flavour === "myoxus:page") {
      return false;
    }
    cursor = store.getParent(cursor.id);
  }
  return false;
}

function parseHeadingLevel(
  heading: PageLine["heading"],
): 1 | 2 | 3 | 4 | 5 | 6 | null {
  switch (heading) {
    case "h1":
      return 1;
    case "h2":
      return 2;
    case "h3":
      return 3;
    case "h4":
      return 4;
    case "h5":
      return 5;
    case "h6":
      return 6;
    default:
      return null;
  }
}

function defaultGroupForSegment(segment: FindSegment): FindSegmentGroup {
  if (segment.group) return segment.group;
  switch (segment.targetKind) {
    case "page-title":
      return { key: "page:title", kind: "title" };
    case "page-table-cell":
      return { key: "page:table", kind: "table" };
    case "page-code":
      return { key: "page:code", kind: "code" };
    case "page-caption":
      return { key: "page:caption", kind: "caption" };
    case "edgeless-frame-title":
      return {
        key: segment.frameId ? `frame:${segment.frameId}` : "edgeless:frame",
        kind: "frame",
      };
    case "edgeless-group-title":
      return { key: "edgeless:group", kind: "group" };
    case "edgeless-text":
      return { key: "edgeless:edgeless-text", kind: "edgeless-text" };
    case "edgeless-note-block":
      return { key: "edgeless:note", kind: "note" };
    case "edgeless-element-text":
      return { key: "edgeless:text", kind: "text" };
    default:
      return { key: "page:body", kind: "body" };
  }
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
    group?: FindSegmentGroup;
  },
) {
  const rowIds = sortedTableIds(model.props.rows);
  const colIds = sortedTableIds(model.props.columns);
  const cells = model.props.cells ?? {};
  const group: FindSegmentGroup = meta?.group ?? {
    key: "page:table",
    kind: "table",
  };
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
        group,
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
    group?: FindSegmentGroup;
  },
) {
  const yText = model.props.text?.yText;
  if (yText) {
    segments.push({
      id: `code:${model.id}`,
      storage: "ytext",
      targetKind: meta?.inEdgeless ? "edgeless-note-block" : "page-code",
      group: meta?.group ?? { key: "page:code", kind: "code" },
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
  meta?: {
    noteId?: string;
    frameId?: string;
    xywh?: string;
    group?: FindSegmentGroup;
  },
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
    group: meta?.group ?? { key: "page:caption", kind: "caption" },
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
    group?: FindSegmentGroup;
  },
) {
  segments.push({
    id: `text:${line.model.id}`,
    storage: "ytext",
    targetKind: meta?.inEdgeless ? "edgeless-note-block" : "page-text",
    group: meta?.group ?? { key: "page:body", kind: "body" },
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
      group: { key: "page:title", kind: "title" },
      blockId: titleLine.model.id,
      propName: "title",
      yText: titleLine.text,
      getText: () => titleLine.text.toString(),
      modeScope: "page",
      isTitle: true,
      protected: false,
    });
  }

  let activeHeading: FindSegmentGroup | null = null;
  const footnoteGroup: FindSegmentGroup = {
    key: "page:footnote",
    kind: "footnote",
  };

  for (const item of content.order) {
    if (EXCLUDED_FLAVOURS.has(item.model.flavour)) continue;
    const owningNote = findOwningNote(store, item.model);
    const scope = noteModeScope(owningNote);
    const noteId = owningNote?.id;
    const inFootnote = isInsideFootnoteDefinition(store, item.model);

    if (!inFootnote && item.kind === "text" && item.heading) {
      const level = parseHeadingLevel(item.heading);
      const headingLabel = extractPlainTextElidingSentinels(item.text);
      if (level !== null && headingLabel.length > 0) {
        activeHeading = {
          key: `heading:${item.model.id}`,
          kind: "heading",
          label: headingLabel,
          headingLevel: level,
        };
      }
    }

    const resolveGroup = (fallbackKind: FindGroupKind): FindSegmentGroup => {
      if (inFootnote) return footnoteGroup;
      if (activeHeading) return activeHeading;
      return { key: `page:${fallbackKind}`, kind: fallbackKind };
    };

    switch (item.kind) {
      case "text":
      case "quote":
      case "bulleted":
      case "numbered":
      case "todo":
        pushLineSegment(segments, item, scope, {
          noteId,
          group: resolveGroup("body"),
        });
        break;
      case "table":
        pushTableSegments(segments, item.model, scope, {
          noteId,
          group: resolveGroup("table"),
        });
        break;
      case "code":
        pushCodeSegments(segments, item.model, scope, {
          noteId,
          group: resolveGroup("code"),
        });
        break;
      case "image":
      case "attachment":
      case "bookmark":
        pushCaptionSegment(segments, item.model, scope, {
          noteId,
          group: resolveGroup("caption"),
        });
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
  meta: {
    noteId?: string;
    frameId?: string;
    xywh?: string;
    group: FindSegmentGroup;
  },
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
          group: meta.group,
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
          group: meta.group,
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

function edgelessElementGroupKind(type: string): FindGroupKind {
  switch (type) {
    case "shape":
      return "shape";
    case "connector":
      return "connector";
    case "group":
      return "group";
    default:
      return "text";
  }
}

function collectSurfaceElementSegments(
  surface: SurfaceBlockModel,
  frames: ReadonlyArray<{ id: string; rect: ParsedRect; area: number }>,
  resolveFrameGroup: (frameId: string) => FindSegmentGroup,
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
    const fallbackKind = edgelessElementGroupKind(type);
    const group: FindSegmentGroup = frameId
      ? resolveFrameGroup(frameId)
      : { key: `edgeless:${fallbackKind}`, kind: fallbackKind };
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
          group,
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
  const frameGroupMap = new Map<string, FindSegmentGroup>();
  for (const frame of frameModels) {
    const titleLabel = frame.props.title?.yText
      ? extractPlainTextElidingSentinels(frame.props.title.yText)
      : "";
    frameGroupMap.set(frame.id, {
      key: `frame:${frame.id}`,
      kind: "frame",
      label: titleLabel.length > 0 ? titleLabel : undefined,
    });
    const rect = parseXywh(frame.props.xywh);
    if (rect) {
      frames.push({ id: frame.id, rect, area: rect.w * rect.h });
      frameRectMap.set(frame.id, rect);
    }
  }
  const resolveFrameGroup = (frameId: string): FindSegmentGroup =>
    frameGroupMap.get(frameId) ?? { key: `frame:${frameId}`, kind: "frame" };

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
            group: resolveFrameGroup(frame.id),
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
    collectSurfaceElementSegments(
      surface,
      frames,
      resolveFrameGroup,
      entries,
      nextOrder,
    );

    for (const child of surface.children) {
      if (child.flavour !== "myoxus:edgeless-text") continue;
      const xywh = (child as { props?: { xywh?: string } }).props?.xywh;
      const rect = parseXywh(xywh);
      const frameId = findContainingFrameId(rect, frames);
      const group: FindSegmentGroup = frameId
        ? resolveFrameGroup(frameId)
        : { key: "edgeless:edgeless-text", kind: "edgeless-text" };
      const childSegments: FindSegment[] = [];
      collectNoteChildSegments(
        child,
        "edgeless",
        "edgeless-text",
        { frameId, xywh, group },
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
    const group: FindSegmentGroup = frameId
      ? resolveFrameGroup(frameId)
      : { key: "edgeless:note", kind: "note" };
    const noteSegments: FindSegment[] = [];
    collectNoteChildSegments(
      note,
      modeScope,
      "edgeless-note-block",
      { noteId: note.id, frameId, xywh, group },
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

function normalizeSnippetInlineWhitespace(text: string): string {
  return text.replace(/[\r\n\t]+/gu, " ").replace(/ {2,}/gu, " ");
}

function trimContextBefore(
  rawBefore: string,
  maxBefore: number,
  hadEarlierContent: boolean,
): { readonly text: string; readonly truncated: boolean } {
  const normalized = normalizeSnippetInlineWhitespace(rawBefore).replace(
    /^ +/u,
    "",
  );
  if (normalized.length <= maxBefore) {
    return { text: normalized, truncated: hadEarlierContent };
  }
  const sliceStart = normalized.length - maxBefore;
  const charJustBefore = normalized[sliceStart - 1] ?? "";
  let tail = normalized.slice(sliceStart);
  if (charJustBefore !== " ") {
    const firstSpace = tail.indexOf(" ");
    if (firstSpace > 0 && firstSpace <= Math.floor(maxBefore / 2)) {
      tail = tail.slice(firstSpace + 1);
    }
  }
  return { text: tail.replace(/^ +/u, ""), truncated: true };
}

function trimContextAfter(
  rawAfter: string,
  maxAfter: number,
  hasLaterContent: boolean,
): { readonly text: string; readonly truncated: boolean } {
  const normalized = normalizeSnippetInlineWhitespace(rawAfter).replace(
    / +$/u,
    "",
  );
  if (normalized.length <= maxAfter) {
    return { text: normalized, truncated: hasLaterContent };
  }
  const charJustAfter = normalized[maxAfter] ?? "";
  let head = normalized.slice(0, maxAfter);
  if (charJustAfter !== " ") {
    const lastSpace = head.lastIndexOf(" ");
    if (lastSpace >= Math.ceil(maxAfter / 2)) {
      head = head.slice(0, lastSpace);
    }
  }
  return { text: head.replace(/ +$/u, ""), truncated: true };
}

function clampMatchSnippetText(text: string, maxMatch: number): string {
  const normalized = normalizeSnippetInlineWhitespace(text);
  if (normalized.length <= maxMatch) return normalized;
  return `${normalized.slice(0, Math.max(1, maxMatch - 1)).trimEnd()}…`;
}

/**
 * Lazily extracts a bounded surrounding plain-text context snippet for a single
 * match, eliding inline-object sentinels cleanly without scanning outside a
 * local character window around `[match.start, match.end)`.
 */
export function extractMatchSnippet(
  match: FindMatch,
  options?: FindMatchSnippetOptions,
): FindMatchSnippet {
  const maxBefore = Math.max(
    4,
    options?.maxBefore ?? DEFAULT_SNIPPET_MAX_BEFORE,
  );
  const maxAfter = Math.max(4, options?.maxAfter ?? DEFAULT_SNIPPET_MAX_AFTER);
  const maxMatch = Math.max(8, options?.maxMatch ?? DEFAULT_SNIPPET_MAX_MATCH);

  const start = Math.max(0, match.start);
  const end = Math.max(start, match.end);
  const beforeWindowStart = Math.max(0, start - maxBefore * 4);
  const afterWindowEnd = end + maxAfter * 4;

  let rawBefore = "";
  let rawMatch = "";
  let rawAfter = "";
  let hadEarlierContent = false;
  let hasLaterContent = false;
  let pendingAfterSpace = false;

  const { segment } = match;
  if (segment.storage === "ytext" && segment.yText) {
    const delta = segment.yText.toDelta() as Array<{
      insert: unknown;
      attributes?: Record<string, unknown>;
    }>;
    let offset = 0;

    for (const op of delta) {
      const isString = typeof op.insert === "string";
      const opLen = isString ? (op.insert as string).length : 1;
      const opStart = offset;
      const opEnd = offset + opLen;
      offset = opEnd;

      if (op.attributes?.del !== undefined && op.attributes?.del !== null) {
        // Elide WordDoc tracked-deleted runs cleanly without leaking deleted text into snippets.
        continue;
      }

      if (!isString || hasInlineSentinelAttribute(op.attributes)) {
        // Elide inline-object sentinels while keeping a single space between
        // neighboring words so surrounding text never collapses together.
        if (opEnd > beforeWindowStart && opStart < start) {
          if (rawBefore.length > 0 && !rawBefore.endsWith(" ")) {
            rawBefore += " ";
          }
        } else if (opStart >= end && opStart < afterWindowEnd) {
          pendingAfterSpace = true;
        }
        continue;
      }

      const text = op.insert as string;

      if (opStart < beforeWindowStart) {
        const prefixSlice = text.slice(
          0,
          Math.min(opLen, beforeWindowStart - opStart),
        );
        if (prefixSlice.trim().length > 0) {
          hadEarlierContent = true;
        }
      }

      if (opEnd > beforeWindowStart && opStart < start) {
        const from = Math.max(0, beforeWindowStart - opStart);
        const to = Math.min(opLen, start - opStart);
        if (to > from) {
          rawBefore += text.slice(from, to);
        }
      }

      if (opEnd > start && opStart < end) {
        const from = Math.max(0, start - opStart);
        const to = Math.min(opLen, end - opStart);
        if (to > from) {
          rawMatch += text.slice(from, to);
        }
      }

      if (opEnd > end && opStart < afterWindowEnd) {
        const from = Math.max(0, end - opStart);
        const to = Math.min(opLen, afterWindowEnd - opStart);
        if (to > from) {
          const chunk = text.slice(from, to);
          if (pendingAfterSpace && chunk.length > 0 && !chunk.startsWith(" ")) {
            if (!rawAfter.endsWith(" ")) {
              rawAfter += " ";
            }
          }
          pendingAfterSpace = false;
          rawAfter += chunk;
        }
      }

      if (opEnd > afterWindowEnd) {
        const suffixSlice = text.slice(Math.max(0, afterWindowEnd - opStart));
        if (suffixSlice.trim().length > 0) {
          hasLaterContent = true;
          break;
        }
      }
    }
  } else {
    const fullText = segment.getText();
    const clampedStart = Math.min(start, fullText.length);
    const clampedEnd = Math.min(end, fullText.length);
    const winStart = Math.min(beforeWindowStart, clampedStart);
    const winEnd = Math.min(afterWindowEnd, fullText.length);
    hadEarlierContent =
      winStart > 0 && fullText.slice(0, winStart).trim().length > 0;
    hasLaterContent =
      winEnd < fullText.length && fullText.slice(winEnd).trim().length > 0;
    rawBefore = fullText.slice(winStart, clampedStart);
    rawMatch = fullText.slice(clampedStart, clampedEnd);
    rawAfter = fullText.slice(clampedEnd, winEnd);
  }

  const beforeResult = trimContextBefore(
    rawBefore,
    maxBefore,
    hadEarlierContent,
  );
  const afterResult = trimContextAfter(rawAfter, maxAfter, hasLaterContent);
  const resolvedMatch = clampMatchSnippetText(rawMatch || match.text, maxMatch);

  return {
    before: beforeResult.text,
    match: resolvedMatch,
    after: afterResult.text,
    truncatedBefore: beforeResult.truncated,
    truncatedAfter: afterResult.truncated,
  };
}

/**
 * Materializes a paginated, consecutively grouped slice of match snippets.
 * Only extracts snippets for the visible `[0, limit)` window so documents with
 * thousands of matches stay strictly bounded in CPU and memory.
 */
export function buildMatchSnippetPage(
  matches: readonly FindMatch[],
  options?: {
    readonly limit?: number;
    readonly snippetOptions?: FindMatchSnippetOptions;
  },
): FindMatchSnippetPage {
  const totalCount = matches.length;
  const requestedLimit = options?.limit ?? FIND_SNIPPET_PAGE_SIZE;
  const visibleCount = Math.min(
    totalCount,
    Math.max(0, Math.floor(requestedLimit)),
  );

  const groups: Array<{
    readonly key: string;
    readonly group: FindSegmentGroup;
    readonly items: FindMatchSnippetItem[];
  }> = [];

  for (let i = 0; i < visibleCount; i += 1) {
    const match = matches[i]!;
    const group = defaultGroupForSegment(match.segment);
    const snippet = extractMatchSnippet(match, options?.snippetOptions);
    const item: FindMatchSnippetItem = { match, index: i, snippet };

    const lastGroup = groups[groups.length - 1];
    if (lastGroup && lastGroup.key === group.key) {
      lastGroup.items.push(item);
    } else {
      groups.push({
        key: group.key,
        group,
        items: [item],
      });
    }
  }

  return {
    groups,
    visibleCount,
    totalCount,
    hasMore: visibleCount < totalCount,
    remainingCount: totalCount - visibleCount,
  };
}
