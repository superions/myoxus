// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  insertFromMarkdown,
  replaceFromMarkdown,
} from "@myoxus/core/editor/utils";
import {
  BlockIcon,
  EdgelessIcon,
  InsertBleowIcon,
  LinkedPageIcon,
  PageIcon,
} from "@myoxus/icons/react";
import {
  Card,
  Divider,
  Group,
  MyoxusText,
  Stack,
  Title,
} from "@myoxus/ui-facade";
import {
  EdgelessFrameManager,
  EdgelessFrameManagerIdentifier,
} from "@virgultum/editor/blocks/frame";
import {
  EdgelessCRUDIdentifier,
  type SurfaceBlockComponent,
} from "@virgultum/editor/blocks/surface";
import {
  Bound,
  getCommonBoundWithRotation,
  type SerializedXYWH,
} from "@virgultum/editor/global/gfx";
import { RefNodeSlotsProvider } from "@virgultum/editor/inlines/reference";
import {
  type DocMode,
  type FrameBlockModel,
  type ImageBlockModel,
  NoteDisplayMode,
} from "@virgultum/editor/model";
import type { ImageSelection } from "@virgultum/editor/shared/selection";
import {
  DocModeProvider,
  EditPropsStore,
  NotificationProvider,
  TelemetryProvider,
} from "@virgultum/editor/shared/services";
import {
  type BlockComponent,
  BlockSelection,
  type BlockStdScope,
  type EditorHost,
  TextSelection,
} from "@virgultum/editor/std";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { type BlockModel, type Store, Text } from "@virgultum/editor/store";
import { createElement, type ReactNode } from "react";

import { continueInChat, reviewCodeActions } from "../_common/code-actions";
import type { ChatContextValue } from "../conversation/types";
import type { HistoryMessage, StreamObject } from "../conversation/types";
import { StoredAnswerText } from "../components/ai-message-content/stored-answer-text";
import { chatI18n } from "../components/chat-i18n";
import { ChatErrorView } from "../messages/error-view";
import { parseSlideDeckOutline } from "../slides/slide-builder";
import { AIProvider, reportResponse } from "./runtime";
import {
  type AIError,
  type AIUserInfo,
  type MyoxusAIPanelState,
  UnauthorizedError,
} from "./types";

const MAX_INLINE_PREVIEW_CHARS = 120_000;

function parseCssLengthPx(raw: string): number | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const val = Number.parseFloat(trimmed);
  if (!Number.isFinite(val)) return null;
  if (trimmed.endsWith("rem")) return val * 16;
  return val;
}

/** Resolves the first defined Mantine spacing/size CSS variable on `element` in pixels. */
export function mantineLengthPx(element: Element, ...tokens: string[]): number {
  if (typeof getComputedStyle !== "function") return 0;
  const styles = getComputedStyle(element);
  for (const token of tokens) {
    const px = parseCssLengthPx(styles.getPropertyValue(token));
    if (px !== null) return px;
  }
  return 0;
}

/** Locates the active SurfaceBlockComponent on an editor host, if mounted. */
export function getSurfaceElementFromEditor(
  host: EditorHost,
): SurfaceBlockComponent | null {
  const found = host.store.getBlocksByFlavour("myoxus:surface")[0];
  if (!found) return null;
  return (host.view.getBlock(found.id) as SurfaceBlockComponent | null) ?? null;
}

/** Converts a Blob into a data URL string via FileReader. */
export function readBlobAsURL(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.onerror = () =>
      reject(reader.error ?? new Error("Unable to read blob as data URL"));
    reader.readAsDataURL(blob);
  });
}

/** Copies plain text to the browser clipboard with a safe textarea fallback. */
export async function copyText(text: string): Promise<boolean> {
  if (!text) return false;
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fallback below when Clipboard API is blocked in non-secure HTTP origins.
  }
  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "true");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.append(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    return ok;
  } catch {
    return false;
  }
}

/** Coalesces sequential SSE StreamObject entries into display-ready segments. */
export function mergeStreamObjects(
  parts: readonly StreamObject[],
): StreamObject[] {
  const merged: StreamObject[] = [];
  for (const part of parts) {
    const last = merged.at(-1);
    if (last && part.type === "text-delta" && last.type === "text-delta") {
      merged[merged.length - 1] = {
        type: "text-delta",
        textDelta: last.textDelta + part.textDelta,
      };
      continue;
    }
    if (last && part.type === "reasoning" && last.type === "reasoning") {
      merged[merged.length - 1] = {
        type: "reasoning",
        textDelta: last.textDelta + part.textDelta,
      };
      continue;
    }
    if (part.type === "tool-result" || part.type === "tool-call") {
      const idx = merged.findIndex(
        (m) =>
          (m.type === "tool-call" || m.type === "tool-result") &&
          m.toolCallId === part.toolCallId,
      );
      if (idx >= 0) {
        merged[idx] = { ...part };
        continue;
      }
    }
    merged.push({ ...part });
  }
  return merged;
}

/** Extracts plain markdown answer text from coalesced stream objects. */
export function mergeStreamContent(parts: readonly StreamObject[]): string {
  return parts
    .filter(
      (p): p is Extract<StreamObject, { type: "text-delta" }> =>
        p.type === "text-delta",
    )
    .map((p) => p.textDelta)
    .join("");
}

/** Reads the blob of a selected Virgultum image block for Vision prompts. */
export async function readImageBlockBlob(
  host: EditorHost,
  model: BlockModel,
): Promise<Blob | null> {
  const image = model as ImageBlockModel;
  const sourceId = image.props?.sourceId;
  if (!sourceId) return null;
  try {
    return (await host.store.blobSync.get(sourceId)) ?? null;
  } catch {
    return null;
  }
}

function readTextLike(value: unknown): string {
  if (typeof value === "string") return value.trim();
  if (
    value &&
    typeof value === "object" &&
    "toString" in value &&
    typeof value.toString === "function"
  ) {
    return value.toString().trim();
  }
  return "";
}

function extractMermaidBlockText(model: BlockModel): string {
  const props = (
    model as unknown as {
      props?: { title?: unknown; source?: unknown };
    }
  ).props;
  const title = readTextLike(props?.title);
  const source = readTextLike(props?.source);
  if (title && source) return `${title}\n\`\`\`mermaid\n${source}\n\`\`\``;
  if (source) return `\`\`\`mermaid\n${source}\n\`\`\``;
  return title;
}

function extractImageBlockCaption(model: BlockModel): string {
  const props = (
    model as unknown as {
      props?: { caption?: unknown };
    }
  ).props;
  return readTextLike(props?.caption);
}

function collectBlockText(model: BlockModel, depth = 0): string {
  const chunks: string[] = [];
  if (model.flavour === "myoxus:mermaid") {
    const mermaidText = extractMermaidBlockText(model);
    if (mermaidText) chunks.push(mermaidText);
  } else if (model.flavour === "myoxus:image") {
    const caption = extractImageBlockCaption(model);
    if (caption) {
      chunks.push(depth > 0 ? `${"  ".repeat(depth)}${caption}` : caption);
    }
  } else {
    const ownText = model.text?.toString().trim();
    if (ownText) {
      chunks.push(depth > 0 ? `${"  ".repeat(depth)}${ownText}` : ownText);
    }
  }
  for (const child of model.children ?? []) {
    const childText = collectBlockText(child, depth + 1);
    if (childText) chunks.push(childText);
  }
  return chunks.join("\n");
}

export interface ExtractedSelectionPayload {
  markdown: string;
  attachments: Blob[];
  models: BlockModel[];
}

function collectModelsInDocumentOrder(root: BlockModel): BlockModel[] {
  const ordered: BlockModel[] = [];
  const visit = (node: BlockModel) => {
    ordered.push(node);
    for (const child of node.children ?? []) {
      visit(child);
    }
  };
  visit(root);
  return ordered;
}

/**
 * Extracts text, markdown, and image blobs from the active editor selection
 * (Note text/block selection or Edgeless surface selection).
 */
export async function collectEditorSelection(
  host: EditorHost,
): Promise<ExtractedSelectionPayload> {
  const textSel = host.selection.find(TextSelection);
  const blockSels = host.selection.filter(BlockSelection);
  const models: BlockModel[] = [];
  const lines: string[] = [];
  const attachments: Blob[] = [];

  if (textSel) {
    const fromModel = host.store.getModelById(textSel.from.blockId);
    if (fromModel) {
      models.push(fromModel);
      const raw = fromModel.text?.toString() ?? "";
      if (!textSel.to || textSel.to.blockId === textSel.from.blockId) {
        lines.push(
          raw.slice(
            textSel.from.index,
            textSel.from.index + textSel.from.length,
          ),
        );
      } else {
        lines.push(raw.slice(textSel.from.index));
        const toModel = host.store.getModelById(textSel.to.blockId);
        // Include all intermediate blocks between `from` and `to` in document order.
        if (toModel && host.store.root) {
          const ordered = collectModelsInDocumentOrder(host.store.root);
          const fromIdx = ordered.findIndex((b) => b.id === fromModel.id);
          const toIdx = ordered.findIndex((b) => b.id === toModel.id);
          if (fromIdx >= 0 && toIdx > fromIdx + 1) {
            for (let i = fromIdx + 1; i < toIdx; i++) {
              const mid = ordered[i]!;
              models.push(mid);
              if (mid.flavour === "myoxus:image") {
                const blob = await readImageBlockBlob(host, mid);
                if (blob) attachments.push(blob);
              } else {
                const ownText = mid.text?.toString().trim();
                if (ownText) lines.push(ownText);
              }
            }
          }
        }
        if (toModel) {
          models.push(toModel);
          const endRaw = toModel.text?.toString() ?? "";
          lines.push(endRaw.slice(0, textSel.to.index + textSel.to.length));
        }
      }
    }
  } else if (blockSels.length > 0) {
    for (const sel of blockSels) {
      const model = host.store.getModelById(sel.blockId);
      if (!model) continue;
      models.push(model);
      if (model.flavour === "myoxus:image") {
        const blob = await readImageBlockBlob(host, model);
        if (blob) attachments.push(blob);
      } else {
        const text = collectBlockText(model);
        if (text) lines.push(text);
      }
    }
  } else {
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    const selected = gfx?.selection.selectedElements ?? [];
    const visited = new Set<unknown>();

    const markVisited = (item: unknown): boolean => {
      if (!item || typeof item !== "object") return false;
      const id =
        "id" in item && typeof (item as { id?: unknown }).id === "string"
          ? (item as { id: string }).id
          : null;
      if (visited.has(item) || (id && visited.has(id))) return false;
      visited.add(item);
      if (id) visited.add(id);
      return true;
    };

    const collectNestedImageBlobs = async (block: BlockModel) => {
      for (const child of block.children ?? []) {
        if (!markVisited(child)) continue;
        if (child.flavour === "myoxus:image") {
          const blob = await readImageBlockBlob(host, child);
          if (blob) attachments.push(blob);
        }
        await collectNestedImageBlobs(child);
      }
    };

    const resolveFrameChildren = (frame: FrameBlockModel): unknown[] => {
      if (frameManager) {
        return frameManager.resolveFrameContents(frame, {
          recursive: true,
          ordered: true,
        });
      }
      const fallback: unknown[] = [];
      const seen = new Set<unknown>([frame, frame.id]);
      const pushUnique = (candidate: unknown) => {
        if (!candidate || typeof candidate !== "object") return;
        const cid =
          "id" in candidate &&
          typeof (candidate as { id?: unknown }).id === "string"
            ? (candidate as { id: string }).id
            : null;
        if (seen.has(candidate) || (cid && seen.has(cid))) return;
        seen.add(candidate);
        if (cid) seen.add(cid);
        fallback.push(candidate);
      };
      if (Array.isArray(frame.childElements)) {
        for (const child of frame.childElements) pushUnique(child);
      }
      if (gfx && typeof frame.xywh === "string") {
        try {
          for (const child of gfx.getElementsByBound(
            Bound.deserialize(frame.xywh),
          )) {
            pushUnique(child);
          }
        } catch {
          // Ignore malformed xywh in minimal test stubs.
        }
      }
      return fallback;
    };

    const extractCanvasItem = async (item: unknown, targetLines: string[]) => {
      if (!markVisited(item)) return;
      const record = item as {
        flavour?: string;
        type?: string;
        id?: string;
        text?: unknown;
        labelDisplay?: boolean;
        childElements?: unknown[];
        childIds?: string[];
        props?: { title?: unknown; index?: string; presentationIndex?: string };
      };

      if (record.flavour === "myoxus:frame") {
        const frame = item as FrameBlockModel;
        models.push(frame);
        const sectionLines: string[] = [];
        const frameTitle = readTextLike(record.props?.title);
        if (frameTitle) {
          sectionLines.push(`## ${frameTitle}`);
        }
        for (const child of resolveFrameChildren(frame)) {
          await extractCanvasItem(child, sectionLines);
        }
        if (sectionLines.length > 0) {
          targetLines.push(sectionLines.join("\n\n"));
        }
        return;
      }

      if (record.flavour) {
        const block = item as BlockModel;
        models.push(block);
        if (block.flavour === "myoxus:image") {
          const blob = await readImageBlockBlob(host, block);
          if (blob) attachments.push(blob);
          const caption = extractImageBlockCaption(block);
          if (caption) targetLines.push(caption);
        } else if (block.flavour === "myoxus:mermaid") {
          // Mark projected GFX children as visited so diagram shapes do not
          // duplicate the authoritative Mermaid source.
          for (const childId of record.childIds ?? []) {
            visited.add(childId);
          }
          for (const child of record.childElements ?? []) {
            markVisited(child);
          }
          const mermaidText = extractMermaidBlockText(block);
          if (mermaidText) targetLines.push(mermaidText);
        } else {
          const text = collectBlockText(block);
          if (text) targetLines.push(text);
          await collectNestedImageBlobs(block);
        }
        return;
      }

      if (record.type === "group" || Array.isArray(record.childElements)) {
        for (const child of record.childElements ?? []) {
          await extractCanvasItem(child, targetLines);
        }
        return;
      }

      if (record.type === "connector" && record.labelDisplay === false) {
        return;
      }

      const primitiveText = readTextLike(record.text);
      if (primitiveText) targetLines.push(primitiveText);
    };

    const selectedFrames: FrameBlockModel[] = [];
    const otherSelected: unknown[] = [];
    for (const el of selected) {
      if ("flavour" in el && el.flavour === "myoxus:frame") {
        selectedFrames.push(el as FrameBlockModel);
      } else {
        otherSelected.push(el);
      }
    }

    selectedFrames.sort(EdgelessFrameManager.framePresentationComparator);
    for (const frame of selectedFrames) {
      await extractCanvasItem(frame, lines);
    }
    for (const el of otherSelected) {
      await extractCanvasItem(el, lines);
    }
  }

  return {
    markdown: lines.join("\n\n").slice(0, MAX_INLINE_PREVIEW_CHARS),
    attachments,
    models,
  };
}

/** Builds a ChatContextValue snapshot from the active host selection. */
export async function extractSelectedContent(
  host: EditorHost,
): Promise<Partial<ChatContextValue>> {
  const { markdown, attachments } = await collectEditorSelection(host);
  const files = attachments.map(
    (blob, idx) =>
      new File([blob], `selection-${idx + 1}.png`, {
        type: blob.type || "image/png",
      }),
  );
  return {
    ...(markdown ? { quote: markdown, markdown } : {}),
    ...(files.length > 0 ? { images: files } : {}),
  };
}

/** Extracts plain text / markdown representation from a Virgultum Store. */
export async function extractMarkdownFromDoc(doc: Store): Promise<string> {
  if (!doc.root) return "";
  return collectBlockText(doc.root).slice(0, MAX_INLINE_PREVIEW_CHARS);
}

/**
 * Replaces a text or block selection with parsed markdown blocks while
 * preserving surrounding prefix/suffix text when replacing inside a single
 * paragraph.
 */
export async function replace(
  host: EditorHost,
  markdown: string,
  firstBlock: BlockModel | BlockComponent,
  selectedModels: BlockModel[],
  textSelection?: TextSelection,
): Promise<BlockModel[]> {
  const targetModel = "model" in firstBlock ? firstBlock.model : firstBlock;
  const store = host.store;
  const parent = store.getParent(targetModel);
  if (!parent) return [];
  const startIndex = parent.children.findIndex((c) => c.id === targetModel.id);
  if (startIndex < 0) return [];

  if (
    textSelection &&
    (!textSelection.to ||
      textSelection.to.blockId === textSelection.from.blockId) &&
    targetModel.text
  ) {
    const totalLen = targetModel.text.length;
    const fromIdx = Math.max(0, Math.min(textSelection.from.index, totalLen));
    const selLen = Math.max(
      0,
      Math.min(textSelection.from.length, totalLen - fromIdx),
    );
    const hasPrefix = fromIdx > 0;
    const hasSuffix = fromIdx + selLen < totalLen;

    if (hasPrefix || hasSuffix) {
      const fullText = targetModel.text.toString();
      const suffix = fullText.slice(fromIdx + selLen);
      store.captureSync();
      targetModel.text.delete(fromIdx, totalLen - fromIdx);
      const inserted = await insertFromMarkdown(
        host,
        markdown,
        store,
        parent.id,
        startIndex + (hasPrefix ? 1 : 0),
      );
      if (
        !hasPrefix &&
        inserted.length > 0 &&
        store.getModelById(targetModel.id)
      ) {
        store.deleteBlock(targetModel);
      }
      if (suffix && inserted.length > 0) {
        const tail = inserted.at(-1);
        if (tail?.text) {
          tail.text.insert(suffix, tail.text.length);
        } else {
          store.addBlock(
            "myoxus:paragraph",
            { text: new Text(suffix) },
            parent.id,
          );
        }
      }
      store.captureSync();
      return inserted;
    }
  }

  store.captureSync();
  const inserted = await replaceFromMarkdown(
    host,
    markdown,
    store,
    parent.id,
    startIndex,
    targetModel.id,
  );
  for (const extra of selectedModels) {
    if (extra.id !== targetModel.id && store.getModelById(extra.id)) {
      store.deleteBlock(extra);
    }
  }
  store.captureSync();
  return inserted;
}

/** Inserts markdown blocks immediately after the current selection or at note end. */
export async function insertAfterSelection(
  host: EditorHost,
  markdown: string,
  selection?: { text?: TextSelection; blocks?: BlockSelection[] },
): Promise<BlockModel[]> {
  const store = host.store;
  const anchorId =
    selection?.text?.to?.blockId ??
    selection?.text?.from.blockId ??
    selection?.blocks?.at(-1)?.blockId ??
    host.selection.find(TextSelection)?.from.blockId ??
    host.selection.filter(BlockSelection).at(-1)?.blockId;

  if (anchorId) {
    const anchor = store.getModelById(anchorId);
    const parent = anchor ? store.getParent(anchor) : null;
    if (anchor && parent && parent.id !== store.root?.id) {
      const idx = parent.children.findIndex((c) => c.id === anchor.id);
      if (idx >= 0) {
        store.captureSync();
        const created = await insertFromMarkdown(
          host,
          markdown,
          store,
          parent.id,
          idx + 1,
        );
        store.captureSync();
        return created;
      }
    }
  }

  const note = store.getBlocksByFlavour("myoxus:note")[0]?.model;
  if (!note) return [];
  store.captureSync();
  const created = await insertFromMarkdown(
    host,
    markdown,
    store,
    note.id,
    note.children.length,
  );
  store.captureSync();
  return created;
}

/** Creates a new Edgeless Note block positioned next to the current selection. */
export async function insertAsEdgelessNote(
  host: EditorHost,
  markdown: string,
): Promise<string | null> {
  const store = host.store;
  const root = store.root;
  if (!root) return null;
  const gfx = host.std.getOptional(GfxControllerIdentifier);
  const selected = gfx?.selection.selectedElements ?? [];
  let x = 0;
  let y = 0;
  if (selected.length > 0) {
    const firstBound = Bound.deserialize(selected[0]!.xywh);
    x = firstBound.maxX + 48;
    y = firstBound.y;
  } else if (gfx) {
    const center = gfx.viewport.center;
    x = center.x - 240;
    y = center.y - 120;
  }
  store.captureSync();
  const noteId = store.addBlock(
    "myoxus:note",
    { xywh: new Bound(x, y, 480, 120).serialize() },
    root.id,
  );
  await insertFromMarkdown(host, markdown, store, noteId, 0);
  store.captureSync();
  return noteId;
}

export interface MindmapOutlineNode {
  text: string;
  children: MindmapOutlineNode[];
}

function parseIndentedBulletLine(
  rawLine: string,
): { indent: number; label: string } | null {
  let pos = 0;
  let indent = 0;
  while (pos < rawLine.length) {
    const ch = rawLine[pos]!;
    if (ch === "\t") {
      indent += 2;
      pos += 1;
    } else if (/\s/.test(ch)) {
      indent += 1;
      pos += 1;
    } else {
      break;
    }
  }
  if (pos >= rawLine.length) return null;

  const marker = rawLine[pos]!;
  if (marker === "-" || marker === "*" || marker === "+") {
    pos += 1;
  } else if (marker >= "0" && marker <= "9") {
    while (
      pos < rawLine.length &&
      rawLine[pos]! >= "0" &&
      rawLine[pos]! <= "9"
    ) {
      pos += 1;
    }
    if (rawLine[pos] !== ".") return null;
    pos += 1;
  } else {
    return null;
  }

  const wsStart = pos;
  while (pos < rawLine.length && /\s/.test(rawLine[pos]!)) {
    pos += 1;
  }
  if (pos === wsStart) return null;

  const label = rawLine.slice(pos).trim();
  return label ? { indent, label } : null;
}

/** Parses an indented bullet markdown outline into a hierarchical mindmap tree. */
export function parseMindmapOutline(markdown: string): MindmapOutlineNode {
  const root: MindmapOutlineNode = { text: "Mindmap", children: [] };
  const stack: Array<{ indent: number; node: MindmapOutlineNode }> = [
    { indent: -1, node: root },
  ];

  for (const rawLine of markdown.split(/\r?\n/)) {
    const parsed = parseIndentedBulletLine(rawLine);
    if (!parsed) continue;
    const { indent, label } = parsed;
    const item: MindmapOutlineNode = { text: label, children: [] };
    while (stack.length > 1 && stack.at(-1)!.indent >= indent) {
      stack.pop();
    }
    stack.at(-1)!.node.children.push(item);
    stack.push({ indent, node: item });
  }

  return root.children.length === 1 ? root.children[0]! : root;
}

/** Serializes a MindmapOutlineNode tree into Mermaid `mindmap` source syntax. */
export function toMermaidMindmapSource(tree: MindmapOutlineNode): string {
  const lines = ["mindmap"];
  const visit = (node: MindmapOutlineNode, level: number) => {
    const safe = node.text.replace(/[()[\]{}]/g, "").trim() || "Topic";
    lines.push(
      `${"  ".repeat(level)}${level === 1 ? `root((${safe}))` : safe}`,
    );
    for (const child of node.children) visit(child, level + 1);
  };
  visit(tree, 1);
  return lines.join("\n");
}

function renderMindmapBranch(
  node: MindmapOutlineNode,
  depth: number,
  key: string,
): ReactNode {
  return createElement(
    Stack,
    { key, gap: "xs", pl: depth > 0 ? "md" : 0 },
    createElement(
      MyoxusText,
      {
        typographySlot: depth === 0 ? "bodyCompact" : "caption",
        tone: depth === 0 ? "primary" : "secondary",
      },
      depth === 0 ? node.text : `• ${node.text}`,
    ),
    node.children.length > 0
      ? node.children.map((child, idx) =>
          renderMindmapBranch(child, depth + 1, `${key}-${idx}`),
        )
      : null,
  );
}

/** Renders a live Mantine-Facade mindmap outline preview inside the AI panel. */
export function renderMindmapPreview(answer: string): ReactNode {
  const tree = parseMindmapOutline(answer);
  return createElement(
    Card,
    { padding: "sm", withBorder: true },
    renderMindmapBranch(tree, 0, "root"),
  );
}

/** Renders a live Mantine-Facade presentation outline preview inside the AI panel. */
export function renderSlidesPreview(answer: string): ReactNode {
  const slides = parseSlideDeckOutline(answer);
  if (slides.length === 0) return null;
  return createElement(
    Stack,
    { gap: "sm" },
    slides.map((slide, idx) =>
      createElement(
        Card,
        { key: `slide-${idx}`, padding: "sm", withBorder: true },
        createElement(
          Stack,
          { gap: "xs" },
          createElement(
            Group,
            { justify: "space-between" },
            createElement(Title, { order: 6 }, slide.title),
            createElement(
              MyoxusText,
              { typographySlot: "caption", tone: "secondary" },
              `#${idx + 1}`,
            ),
          ),
          slide.sections.length > 0 ? createElement(Divider) : null,
          slide.sections.map((section, sIdx) =>
            createElement(
              Stack,
              { key: `sec-${sIdx}` },
              createElement(
                MyoxusText,
                { typographySlot: "bodyCompact" },
                section.title,
              ),
              section.content
                ? createElement(
                    MyoxusText,
                    { typographySlot: "caption", tone: "secondary" },
                    section.content.length > 180
                      ? `${section.content.slice(0, 177)}…`
                      : section.content,
                  )
                : null,
            ),
          ),
        ),
      ),
    ),
  );
}

/** Renders streamed markdown answers inside the inline AI panel. */
export function renderMarkdownAnswer(
  host: EditorHost,
  answer: string,
  _state?: MyoxusAIPanelState,
): ReactNode {
  return createElement(StoredAnswerText, { host, text: answer });
}

/** Renders localized Copilot transport/auth errors via AGPL ChatErrorView. */
export function AIChatErrorRenderer(
  error: AIError,
  _host?: EditorHost | null,
  retry?: () => void,
): ReactNode {
  const t = chatI18n();
  if (error instanceof UnauthorizedError) {
    return createElement(ChatErrorView, {
      text: t["com.myoxus.ai.chat-panel.login-required"](),
      action: t["com.myoxus.auth.sign.in"](),
      onAction: () => AIProvider.slots.requestLogin.next(),
    });
  }
  return createElement(ChatErrorView, {
    text: t["com.myoxus.ai.chat-panel.error"](),
    details: error.message,
    action: t["Retry"](),
    onAction: () => {
      reportResponse("result:retry");
      retry?.();
    },
  });
}

// ---------------------------------------------------------------------------
// Chat & Code Block Action Bridges (consumed by Chat Hosts & PageCode)
// ---------------------------------------------------------------------------

const AI_CHAT_ACTION_ICON_SIZE =
  "calc(var(--mantine-spacing-lg) + var(--mantine-spacing-xs))";

export interface ChatAction {
  icon: ReactNode;
  title: string;
  toast: string;
  testId?: string;
  showWhen: (host: EditorHost) => boolean;
  handler: (
    host: EditorHost,
    content: string,
    selection?: {
      text?: TextSelection;
      blocks?: BlockSelection[];
      images?: ImageSelection[];
    },
    sessionId?: string,
    messageId?: string,
  ) => Promise<boolean> | boolean;
}

function getViewportCenter(mode: DocMode, std: BlockStdScope) {
  const center = { x: 400, y: 50 };
  if (mode === "page") {
    const viewport = std.getOptional(EditPropsStore)?.getStorage("viewport");
    if (viewport) {
      if ("xywh" in viewport) {
        const bound = Bound.deserialize(viewport.xywh);
        center.x = bound.x + bound.w / 2;
        center.y = bound.y + bound.h / 2;
      } else {
        center.x = viewport.centerX;
        center.y = viewport.centerY;
      }
    }
  } else {
    const viewport = std.getOptional(GfxControllerIdentifier)?.viewport;
    if (viewport) {
      center.x = viewport.centerX;
      center.y = viewport.centerY;
    }
  }
  return center;
}

function addAIChatBlock(
  host: EditorHost,
  messages: HistoryMessage[],
  sessionId: string,
  viewportCenter: { x: number; y: number },
  index: string,
) {
  if (!messages.length || !sessionId) return undefined;
  const { store } = host;
  const surfaceBlock = store
    .getAllModels()
    .find((block) => block.flavour === "myoxus:surface");
  if (!surfaceBlock) return undefined;

  const width = 300;
  const height = 320;
  const bound = new Bound(
    viewportCenter.x - width / 2,
    viewportCenter.y - height / 2,
    width,
    height,
  );
  return store.addBlock(
    "myoxus:embed-ai-chat",
    {
      xywh: bound.serialize(),
      messages: JSON.stringify(messages),
      index,
      sessionId,
      rootWorkspaceId: store.workspace.id,
      rootDocId: store.id,
    },
    surfaceBlock.id,
  );
}

export const PAGE_INSERT: ChatAction = {
  icon: createElement(InsertBleowIcon, {
    width: AI_CHAT_ACTION_ICON_SIZE,
    height: AI_CHAT_ACTION_ICON_SIZE,
  }),
  get title() {
    return chatI18n()["com.myoxus.common.insert"]();
  },
  get toast() {
    return chatI18n()["com.myoxus.ai.chat-panel.inserted"]();
  },
  testId: "chat-action-insert-below",
  showWhen: (host) => !host.std.store.readonly$.value,
  handler: async (host, content, selection) => {
    reportResponse("result:insert");
    const inserted = await insertAfterSelection(host, content, selection);
    return inserted.length > 0;
  },
};

export const ADD_TO_EDGELESS_AS_NOTE: ChatAction = {
  icon: createElement(EdgelessIcon, {
    width: AI_CHAT_ACTION_ICON_SIZE,
    height: AI_CHAT_ACTION_ICON_SIZE,
  }),
  get title() {
    return chatI18n()["com.myoxus.ai.chat-panel.add-as-note"]();
  },
  get toast() {
    return chatI18n()["com.myoxus.ai.chat-panel.note-created"]();
  },
  testId: "chat-action-add-note",
  showWhen: (host) => !host.std.store.readonly$.value,
  handler: async (host, content) => {
    reportResponse("result:add-note");
    const { store } = host;
    if (!store.root) return false;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const elements = gfx?.selection.selectedElements ?? [];
    const props: { displayMode: NoteDisplayMode; xywh?: SerializedXYWH } = {
      displayMode: NoteDisplayMode.EdgelessOnly,
    };
    if (elements.length > 0) {
      const bound = getCommonBoundWithRotation(
        elements.map((e) => Bound.deserialize(e.xywh)),
      );
      props.xywh = new Bound(bound.x, bound.maxY + 10, bound.w).serialize();
    } else if (gfx) {
      const center = gfx.viewport.center;
      props.xywh = new Bound(
        center.x - 240,
        center.y - 120,
        480,
        120,
      ).serialize();
    }
    store.captureSync();
    const id = store.addBlock("myoxus:note", props, store.root.id);
    await insertFromMarkdown(host, content, store, id, 0);
    store.captureSync();
    gfx?.selection.set({ elements: [id], editing: false });
    return true;
  },
};

export const EDGELESS_INSERT: ChatAction = {
  icon: createElement(InsertBleowIcon, {
    width: AI_CHAT_ACTION_ICON_SIZE,
    height: AI_CHAT_ACTION_ICON_SIZE,
  }),
  get title() {
    return chatI18n()["com.myoxus.common.insert"]();
  },
  get toast() {
    return chatI18n()["com.myoxus.ai.chat-panel.inserted"]();
  },
  testId: "chat-action-edgeless-insert",
  showWhen: (host) => !host.std.store.readonly$.value,
  handler: async (host, content, selection) => {
    if (selection?.text || (selection?.blocks && selection.blocks.length > 0)) {
      reportResponse("result:insert");
      const inserted = await insertAfterSelection(host, content, selection);
      return inserted.length > 0;
    }
    return Boolean(await ADD_TO_EDGELESS_AS_NOTE.handler(host, content));
  },
};

export const SAVE_AS_DOC: ChatAction = {
  icon: createElement(PageIcon, {
    width: AI_CHAT_ACTION_ICON_SIZE,
    height: AI_CHAT_ACTION_ICON_SIZE,
  }),
  get title() {
    return chatI18n()["com.myoxus.ai.chat-panel.save-as-doc"]();
  },
  get toast() {
    return chatI18n()["com.myoxus.ai.chat-panel.doc-created"]();
  },
  testId: "chat-action-save-doc",
  showWhen: () => true,
  handler: async (host, content) => {
    reportResponse("result:add-page");
    const collection = host.store.workspace;
    const nextDoc = collection.createDoc().getStore();
    try {
      nextDoc.load();
      const pageId = nextDoc.addBlock("myoxus:page");
      nextDoc.addBlock("myoxus:surface", {}, pageId);
      const noteId = nextDoc.addBlock("myoxus:note", {}, pageId);
      // Write into destination Store before navigation replaces the source editor.
      await insertFromMarkdown(host, content, nextDoc, noteId, 0);
      if (!nextDoc.getModelById(noteId)?.children.length) {
        throw new Error("The saved answer has no importable content");
      }
    } catch (error) {
      collection.removeDoc(nextDoc.id);
      console.error(error);
      host.std
        .getOptional(NotificationProvider)
        ?.toast(chatI18n()["com.myoxus.workspace-home.layout.save-failed"]());
      return false;
    }

    host.std.getOptional(RefNodeSlotsProvider)?.docLinkClicked.next({
      pageId: nextDoc.id,
      host,
    });
    return true;
  },
};

export const SAVE_AS_BLOCK: ChatAction = {
  icon: createElement(BlockIcon, {
    width: AI_CHAT_ACTION_ICON_SIZE,
    height: AI_CHAT_ACTION_ICON_SIZE,
  }),
  get title() {
    return chatI18n()["com.myoxus.ai.chat-panel.save-as-block"]();
  },
  get toast() {
    return chatI18n()["com.myoxus.ai.chat-panel.block-saved"]();
  },
  testId: "chat-action-save-block",
  showWhen: (host) => !host.std.store.readonly$.value,
  handler: async (host, _content, _selection, chatSessionId, messageId) => {
    if (!messageId || !chatSessionId) return false;
    const notificationService = host.std.getOptional(NotificationProvider);
    const docModeService = host.std.getOptional(DocModeProvider);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!gfx) return false;
    const curMode = docModeService?.getEditorMode() ?? "page";
    const viewportCenter = getViewportCenter(curMode, host.std);
    const newBlockIndex = gfx.layer.generateIndex();
    if (curMode !== "edgeless") {
      docModeService?.setEditorMode("edgeless" as DocMode);
      notificationService?.notify({
        title: chatI18n()["com.myoxus.ai.chat-panel.save-as-block"](),
        accent: "info",
        message: chatI18n()["com.myoxus.ai.chat-panel.block-mode"](),
        onClose: () => {},
      });
    }

    try {
      const newSessionId = await AIProvider.forkChat?.({
        workspaceId: host.store.workspace.id,
        docId: host.store.id,
        sessionId: chatSessionId,
        latestMessageId: messageId,
      });
      if (!newSessionId) return false;

      const userInfo = await Promise.resolve(AIProvider.userInfo);
      const forkMessages = await queryHistoryMessages(
        host.store.workspace.id,
        newSessionId,
        host.store.id,
      );
      const messages = constructUserInfoWithMessages(forkMessages, userInfo);
      const blockId = addAIChatBlock(
        host,
        messages,
        newSessionId,
        viewportCenter,
        newBlockIndex,
      );
      if (!blockId) return false;

      host.std.getOptional(TelemetryProvider)?.track("CanvasElementAdded", {
        control: "manually save",
        page: "whiteboard editor",
        module: "ai chat panel",
        segment: "right sidebar",
        type: "chat block",
        category: "root",
      });
      return true;
    } catch (err) {
      console.error(err);
      notificationService?.notify({
        title: chatI18n()["com.myoxus.ai.chat-panel.block-save-failed"](),
        accent: "error",
        onClose: () => {},
      });
      return false;
    }
  },
};

export const CREATE_AS_LINKED_DOC: ChatAction = {
  icon: createElement(LinkedPageIcon, {
    width: AI_CHAT_ACTION_ICON_SIZE,
    height: AI_CHAT_ACTION_ICON_SIZE,
  }),
  get title() {
    return chatI18n()["com.myoxus.editor.toolbar.create-linked-doc"]();
  },
  get toast() {
    return chatI18n()["com.myoxus.ai.chat-panel.doc-created"]();
  },
  testId: "chat-action-create-linked-doc",
  showWhen: (host) => !host.std.store.readonly$.value,
  handler: async (host, content) => {
    reportResponse("result:add-page");
    const { store } = host;
    const surfaceBlock = store
      .getAllModels()
      .find((block) => block.flavour === "myoxus:surface");
    if (!surfaceBlock) return false;
    const mode = host.std.getOptional(DocModeProvider)?.getEditorMode();
    if (mode !== "edgeless") return false;

    const newDoc = store.workspace.createDoc().getStore();
    try {
      newDoc.load();
      const rootId = newDoc.addBlock("myoxus:page");
      newDoc.addBlock("myoxus:surface", {}, rootId);
      const noteId = newDoc.addBlock("myoxus:note", {}, rootId);
      await insertFromMarkdown(host, content, newDoc, noteId, 0);
    } catch (error) {
      store.workspace.removeDoc(newDoc.id);
      console.error(error);
      return false;
    }

    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const elements = gfx?.selection.selectedElements ?? [];
    const width = 364;
    const height = 390;
    let x = 0;
    let y = 0;
    if (elements.length) {
      const bound = getCommonBoundWithRotation(
        elements.map((e) => Bound.deserialize(e.xywh)),
      );
      x = bound.x;
      y = bound.y + bound.h + 100;
    }
    if (!Number.isFinite(x) || !Number.isFinite(y) || elements.length === 0) {
      const viewportCenter = getViewportCenter(mode, host.std);
      x = viewportCenter.x - width / 2;
      y = viewportCenter.y - height / 2;
    }

    host.std.getOptional(EdgelessCRUDIdentifier)?.addBlock(
      "myoxus:embed-linked-doc",
      {
        xywh: `[${x}, ${y}, ${width}, ${height}]`,
        style: "vertical",
        pageId: newDoc.id,
      },
      surfaceBlock.id,
    );
    return true;
  },
};

export const PageEditorActions: ChatAction[] = [
  PAGE_INSERT,
  SAVE_AS_DOC,
  SAVE_AS_BLOCK,
];

export const EdgelessEditorActions: ChatAction[] = [
  EDGELESS_INSERT,
  ADD_TO_EDGELESS_AS_NOTE,
  SAVE_AS_DOC,
  SAVE_AS_BLOCK,
];

export const ChatBlockPeekViewActions: ChatAction[] = [
  ADD_TO_EDGELESS_AS_NOTE,
  CREATE_AS_LINKED_DOC,
];

export function constructUserInfoWithMessages(
  messages: HistoryMessage[],
  userInfo?: AIUserInfo | null,
): HistoryMessage[] {
  if (!userInfo) return messages;
  return messages.map((msg) =>
    msg.role === "user"
      ? ({
          ...msg,
          userId: msg.userId ?? userInfo.id,
          userName: msg.userName ?? userInfo.name,
          avatarUrl: msg.avatarUrl ?? userInfo.avatarUrl ?? undefined,
        } as HistoryMessage)
      : msg,
  );
}

export async function queryHistoryMessages(
  workspaceId: string,
  sessionId: string,
  docId?: string,
): Promise<HistoryMessage[]> {
  const chats = await AIProvider.histories?.chats(workspaceId, docId, {
    sessionId,
  });
  const matched = chats?.find((c) => c.sessionId === sessionId) ?? chats?.[0];
  return (matched?.messages as HistoryMessage[] | undefined) ?? [];
}

export { continueInChat, reviewCodeActions };

export function isHostEdgeless(host: EditorHost): boolean {
  return host.std.getOptional(DocModeProvider)?.getEditorMode() === "edgeless";
}
