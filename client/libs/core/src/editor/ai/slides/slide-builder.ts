// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  EdgelessFrameManager,
  EdgelessFrameManagerIdentifier,
} from "@virgultum/editor/blocks/frame";
import type {
  PresentationLayoutElementSnapshot,
  PresentationLayoutSnapshot,
  PresentationTemplateApplyPayload,
} from "@virgultum/editor/fragments/frame-panel";
import { createTemplateJob } from "@virgultum/editor/gfx/template";
import { Bound } from "@virgultum/editor/global/gfx";
import { FontFamily, type FrameBlockModel } from "@virgultum/editor/model";
import type { EditorHost } from "@virgultum/editor/std";
import {
  type DeckRole,
  generateKeyBetweenV2,
  GfxControllerIdentifier,
  type PresentationDeckMeta,
} from "@virgultum/editor/std/gfx";
import { nanoid } from "@virgultum/editor/store";
import { z } from "zod";

import { getSurfaceElementFromEditor } from "../engine/editor-context";
import { AIProvider } from "../engine/runtime";
import { SLIDE_BACKGROUND_URLS } from "./slide-backgrounds";

export interface ResolvedPresentationTemplate {
  applyPayload: PresentationTemplateApplyPayload;
  assets: Array<{ key: string; blob: Blob }>;
}

export type PresentationTemplateResolver = (
  boundTemplateId?: string | null,
) => Promise<ResolvedPresentationTemplate | null>;

export interface SlideDeckBuilderOptions {
  /**
   * Optional resolver returning the active or workspace-default
   * `presentationTemplate` layouts and assets. Defaults to
   * `AIProvider.presentationTemplate`.
   */
  resolvePresentationTemplate?: PresentationTemplateResolver;
}

export interface SlideSection {
  title: string;
  content: string;
  keywords: string;
}

export interface SlideSpec {
  isCover: boolean;
  title: string;
  sections: SlideSection[];
}

const SlideSectionInputSchema = z.object({
  title: z.string().trim().min(1),
  content: z.string().optional().default(""),
  keywords: z.string().optional().default(""),
});

const SlideLineSchema = z.object({
  page: z.number().int().positive().optional(),
  title: z.string().trim().min(1),
  sections: z.array(SlideSectionInputSchema).default([]),
});

const SlideArraySchema = z.array(SlideLineSchema);
const SlideDeckEnvelopeSchema = z.object({
  slides: SlideArraySchema,
});

function stripCodeFences(raw: string): string {
  return raw
    .split(/\r?\n/)
    .filter((line) => !/^\s*```[a-zA-Z0-9_-]*\s*$/.test(line))
    .join("\n")
    .trim();
}

function toSlideSpecs(
  entries: ReadonlyArray<z.infer<typeof SlideLineSchema>>,
): SlideSpec[] {
  const ordered = entries
    .map((entry, idx) => ({ entry, idx }))
    .sort((a, b) => {
      const aPage = a.entry.page ?? Number.MAX_SAFE_INTEGER;
      const bPage = b.entry.page ?? Number.MAX_SAFE_INTEGER;
      if (aPage !== bPage) return aPage - bPage;
      return a.idx - b.idx;
    });

  return ordered.map(({ entry }, index) => ({
    isCover: index === 0,
    title: entry.title.trim(),
    sections: entry.sections.map((section) => ({
      title: section.title.trim(),
      content: section.content.trim(),
      keywords: section.keywords.trim(),
    })),
  }));
}

interface BulletNode {
  text: string;
  children: BulletNode[];
}

function parseMarkdownBulletLine(
  rawLine: string,
): { indent: number; text: string } | null {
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

  const text = rawLine.slice(pos).trim();
  return text ? { indent, text } : null;
}

function parseMarkdownBulletFallback(cleaned: string): SlideSpec[] {
  const roots: BulletNode[] = [];
  const stack: Array<{ indent: number; node: BulletNode }> = [];

  for (const rawLine of cleaned.split(/\r?\n/)) {
    const parsed = parseMarkdownBulletLine(rawLine);
    if (!parsed) continue;
    const { indent, text } = parsed;

    const node: BulletNode = { text, children: [] };
    while (stack.length > 0 && stack.at(-1)!.indent >= indent) {
      stack.pop();
    }
    if (stack.length === 0) {
      roots.push(node);
    } else {
      stack.at(-1)!.node.children.push(node);
    }
    stack.push({ indent, node });
  }

  if (roots.length === 0) return [];

  // Unwrap a single outer deck-title bullet when all its children represent
  // slides that themselves carry section bullets.
  const slideNodes =
    roots.length === 1 &&
    roots[0]!.children.length > 0 &&
    roots[0]!.children.every((child) => child.children.length > 0)
      ? roots[0]!.children
      : roots;

  return slideNodes.map((slideNode, index) => ({
    isCover: index === 0,
    title: slideNode.text,
    sections: slideNode.children.map((sectionNode) => ({
      title: sectionNode.text,
      content: sectionNode.children
        .map((leaf) =>
          [leaf.text, ...leaf.children.map((grand) => grand.text)].join("\n"),
        )
        .join("\n"),
      keywords: "",
    })),
  }));
}

function stripTrailingJsonCommas(text: string): string {
  let out = "";
  let inString = false;
  let escaped = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!;
    if (inString) {
      out += ch;
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      continue;
    }
    if (ch === ",") {
      let j = i + 1;
      while (j < text.length && /\s/.test(text[j]!)) j++;
      if (text[j] === "]" || text[j] === "}") {
        continue;
      }
    }
    out += ch;
  }
  return out;
}

function isSlideLineObjectCandidate(
  value: unknown,
): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const obj = value as Record<string, unknown>;
  // Reject section objects (`{ title, content, keywords }`) from pretty-printed
  // malformed JSON arrays so they are never misclassified as empty slides.
  if (
    ("content" in obj || "keywords" in obj) &&
    !("sections" in obj) &&
    !("page" in obj)
  ) {
    return false;
  }
  return true;
}

function tryParseSlideJsonDocument(candidate: string): SlideSpec[] | null {
  const trimmed = candidate.trim();
  if (!trimmed.startsWith("[") && !trimmed.startsWith("{")) return null;
  for (const attempt of [trimmed, stripTrailingJsonCommas(trimmed)]) {
    try {
      const json: unknown = JSON.parse(attempt);
      if (Array.isArray(json) && json.every(isSlideLineObjectCandidate)) {
        const asArray = SlideArraySchema.safeParse(json);
        if (asArray.success && asArray.data.length > 0) {
          return toSlideSpecs(asArray.data);
        }
      }
      if (
        typeof json === "object" &&
        json !== null &&
        !Array.isArray(json) &&
        Array.isArray((json as Record<string, unknown>).slides) &&
        ((json as Record<string, unknown>).slides as unknown[]).every(
          isSlideLineObjectCandidate,
        )
      ) {
        const asEnvelope = SlideDeckEnvelopeSchema.safeParse(json);
        if (asEnvelope.success && asEnvelope.data.slides.length > 0) {
          return toSlideSpecs(asEnvelope.data.slides);
        }
      }
      return null;
    } catch {
      // Fall through to trailing-comma retry or caller fallback.
    }
  }
  return null;
}

function extractBalancedSliceAt(text: string, start: number): string | null {
  const first = text[start];
  if (first !== "[" && first !== "{") return null;
  const expected: string[] = [first === "[" ? "]" : "}"];
  let inString = false;
  let escaped = false;
  for (let i = start + 1; i < text.length; i++) {
    const ch = text[i]!;
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
      continue;
    }
    if (ch === "[") {
      expected.push("]");
    } else if (ch === "{") {
      expected.push("}");
    } else if (ch === "]" || ch === "}") {
      if (expected.at(-1) !== ch) {
        return null;
      }
      expected.pop();
      if (expected.length === 0) {
        return text.slice(start, i + 1);
      }
    }
  }
  return null;
}

function findBalancedSlideJsonDocument(text: string): SlideSpec[] | null {
  let attempts = 0;
  for (let i = 0; i < text.length && attempts < 256; i++) {
    const ch = text[i];
    if (ch !== "[" && ch !== "{") continue;
    attempts++;
    const slice = extractBalancedSliceAt(text, i);
    if (!slice || slice === text) continue;
    const parsed = tryParseSlideJsonDocument(slice);
    if (parsed && parsed.length > 0) {
      return parsed;
    }
  }
  return null;
}

function extractFencedCodeBlockBodies(raw: string): string[] {
  const bodies: string[] = [];
  let cursor = 0;
  while (cursor < raw.length) {
    const open = raw.indexOf("```", cursor);
    if (open === -1) break;
    let pos = open + 3;
    while (pos < raw.length && /[a-zA-Z0-9_-]/.test(raw[pos]!)) {
      pos += 1;
    }
    while (
      pos < raw.length &&
      raw[pos] !== "\n" &&
      raw[pos] !== "\r" &&
      /\s/.test(raw[pos]!)
    ) {
      pos += 1;
    }
    if (raw[pos] === "\r" && raw[pos + 1] === "\n") {
      pos += 2;
    } else if (raw[pos] === "\n") {
      pos += 1;
    } else {
      cursor = open + 3;
      continue;
    }
    const close = raw.indexOf("```", pos);
    if (close === -1) break;
    bodies.push(raw.slice(pos, close));
    cursor = close + 3;
  }
  return bodies;
}

/**
 * Parses streamed or completed presentation output into typed {@link SlideSpec}
 * items. Accepts whole-document JSON arrays / `{ slides: [...] }` envelopes
 * (including fenced or prose-wrapped responses), canonical server NDJSON slide
 * lines, and finally a deterministic indented-markdown bullet outline fallback.
 * Returns `[]` when no valid slides exist.
 */
export function parseSlideDeckOutline(raw: string): SlideSpec[] {
  // 1. Check fenced code block bodies first so prose preambles/postambles
  //    around fenced JSON arrays or `{ slides: [...] }` envelopes parse intact.
  for (const body of extractFencedCodeBlockBodies(raw)) {
    if (!body) continue;
    const parsed = tryParseSlideJsonDocument(body);
    if (parsed && parsed.length > 0) {
      return parsed;
    }
  }

  const cleaned = stripCodeFences(raw);
  if (!cleaned) return [];

  // 2. Whole-document JSON array or `{ slides: [...] }` envelope (or balanced
  //    JSON slice when surrounded by unfenced conversational prose).
  const directJson = tryParseSlideJsonDocument(cleaned);
  if (directJson && directJson.length > 0) {
    return directJson;
  }
  const wrappedJson = findBalancedSlideJsonDocument(cleaned);
  if (wrappedJson && wrappedJson.length > 0) {
    return wrappedJson;
  }

  // 3. Canonical NDJSON (and streaming JSON array elements with trailing comma).
  const ndjsonEntries: Array<z.infer<typeof SlideLineSchema>> = [];
  for (const rawLine of cleaned.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line.startsWith("{")) continue;
    const candidate = stripTrailingJsonCommas(
      line.endsWith(",") ? line.slice(0, -1).trimEnd() : line,
    );
    try {
      const rawValue: unknown = JSON.parse(candidate);
      if (!isSlideLineObjectCandidate(rawValue)) continue;
      const parsed = SlideLineSchema.safeParse(rawValue);
      if (parsed.success) {
        ndjsonEntries.push(parsed.data);
      }
    } catch {
      // Ignore incomplete streaming NDJSON lines.
    }
  }
  if (ndjsonEntries.length > 0) {
    return toSlideSpecs(ndjsonEntries);
  }

  // 4. Deterministic indented-markdown bullet outline fallback.
  return parseMarkdownBulletFallback(cleaned);
}

/**
 * Serializes typed {@link SlideSpec} items into canonical NDJSON slide lines
 * so streaming updates and preview/builder consumers share one lossless format.
 */
export function serializeSlideDeckOutline(
  slides: readonly SlideSpec[],
): string {
  return slides
    .map((slide, index) =>
      JSON.stringify({
        page: index + 1,
        title: slide.title,
        sections: slide.sections,
      }),
    )
    .join("\n");
}

export interface SlideAsset {
  id: string;
  url: string;
}

/** Alias kept for AIContext consumers expecting slide asset descriptors. */
export type TemplateImage = SlideAsset;

export interface SlideTemplateBlock {
  type: "block";
  id: string;
  flavour: string;
  version: number;
  props: Record<string, unknown>;
  children: SlideTemplateBlock[];
}

export interface SlideTemplatePayload {
  type: "page";
  meta: {
    id: string;
    title: string;
    createDate: number;
    tags: string[];
  };
  blocks: SlideTemplateBlock;
}

export interface BuiltSlide {
  content: SlideTemplatePayload;
  images: SlideAsset[];
}

interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

const SLIDE_W = 1920;
const SLIDE_H = 1080;
const FRAME_PAD = 40;
const MARGIN_X = 96;
const MARGIN_Y = 84;
const TEXT_COLOR = "--myoxus-palette-line-black";
const FRAME_BG = "--myoxus-palette-transparent";
const TEXT_FONT = FontFamily.Poppins;

function serializeRect({ x, y, w, h }: Rect): string {
  return JSON.stringify([x, y, w, h]);
}

function stableIndex(key: string, length: number): number {
  let hash = 2166136261;
  for (let i = 0; i < key.length; i += 1) {
    hash ^= key.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return Math.abs(hash) % length;
}

async function resolveSectionPhoto(
  keywords: string,
  rect: Rect,
): Promise<string | null> {
  const query = keywords.trim();
  if (!query || !AIProvider.photoEngine) return null;
  try {
    const photos = await AIProvider.photoEngine.searchImages({
      query,
      width: Math.round(rect.w),
      height: Math.round(rect.h),
    });
    if (!photos?.length) return null;
    const chosen =
      photos[stableIndex(`${rect.w}x${rect.h}:${query}`, photos.length)];
    return chosen || null;
  } catch {
    return null;
  }
}

function createTextElement(
  id: string,
  index: string,
  text: string,
  rect: Rect,
  fontSize: number,
  fontWeight: "400" | "600" | "700" = "400",
  style?: {
    color?: string;
    fontFamily?: string;
    textAlign?: "left" | "center" | "right";
    deckRole?: DeckRole;
  },
): Record<string, unknown> {
  return {
    id,
    type: "text",
    index,
    seed: Math.floor(Math.random() * 1_000_000_000) + 1,
    xywh: serializeRect(rect),
    rotate: 0,
    text: {
      "myoxus:surface:text": true,
      delta: [{ insert: text }],
    },
    color: style?.color || TEXT_COLOR,
    fontSize,
    fontFamily: style?.fontFamily || TEXT_FONT,
    fontWeight,
    fontStyle: "normal",
    textAlign: style?.textAlign || "left",
    hasMaxWidth: true,
    ...(style?.deckRole ? { deckRole: style.deckRole } : {}),
  };
}

function createImageBlock(
  id: string,
  sourceId: string,
  index: string,
  rect: Rect,
  deckRole?: DeckRole,
): SlideTemplateBlock {
  return {
    type: "block",
    id,
    flavour: "myoxus:image",
    version: 1,
    props: {
      sourceId,
      width: Math.round(rect.w),
      height: Math.round(rect.h),
      index,
      xywh: serializeRect(rect),
      rotate: 0,
      size: 0,
      ...(deckRole ? { deckRole } : {}),
    },
    children: [],
  };
}

const MASTER_DECK_ROLES = new Set<DeckRole>([
  "master-backdrop",
  "master-chrome",
  "slide-number",
]);

function isMasterElement(element: PresentationLayoutElementSnapshot): boolean {
  return (
    element.deckRole !== undefined && MASTER_DECK_ROLES.has(element.deckRole)
  );
}

function resolveCanvasFontFamily(fontName?: string): string {
  const normalized = fontName?.trim().toLowerCase();
  if (!normalized) return TEXT_FONT;
  if (normalized.includes("inter")) return FontFamily.Inter;
  if (normalized.includes("poppins")) return FontFamily.Poppins;
  if (normalized.includes("lora")) return FontFamily.Lora;
  if (normalized.includes("kalam")) return FontFamily.Kalam;
  if (normalized.includes("montserrat")) return FontFamily.Montserrat;
  if (normalized.includes("mono") || normalized.includes("code")) {
    return FontFamily.Inter;
  }
  return fontName!.trim();
}

/**
 * Picks the best matching layout from an external `presentationTemplate` for a
 * generated AI slide based on cover status, section count, and photo presence.
 */
export function selectLayoutForSlideSpec(
  spec: SlideSpec,
  layouts: readonly PresentationLayoutSnapshot[],
  hasPhoto = false,
): PresentationLayoutSnapshot {
  const findByCandidates = (candidates: readonly string[]) => {
    for (const candidate of candidates) {
      const exact = layouts.find(
        (layout) =>
          layout.role.toLowerCase() === candidate ||
          layout.id.toLowerCase() === candidate,
      );
      if (exact) return exact;
    }
    for (const candidate of candidates) {
      const partial = layouts.find(
        (layout) =>
          layout.role.toLowerCase().includes(candidate) ||
          layout.id.toLowerCase().includes(candidate),
      );
      if (partial) return partial;
    }
    return undefined;
  };

  const firstNonTitle = () =>
    layouts.find(
      (layout) =>
        layout.role.toLowerCase() !== "title" &&
        layout.id.toLowerCase() !== "title",
    ) ?? layouts[0]!;

  if (spec.isCover) {
    return findByCandidates(["title", "cover", "hero"]) ?? layouts[0]!;
  }
  if (spec.sections.length === 0) {
    return (
      findByCandidates([
        "section",
        "section-header",
        "content",
        "body",
        "blank",
      ]) ?? firstNonTitle()
    );
  }
  if (spec.sections.length === 1) {
    if (hasPhoto) {
      return (
        findByCandidates([
          "media-text",
          "image-text",
          "media",
          "two-column",
          "content",
        ]) ?? firstNonTitle()
      );
    }
    return (
      findByCandidates(["content", "body", "title-content", "two-column"]) ??
      firstNonTitle()
    );
  }
  if (spec.sections.length === 2) {
    return (
      findByCandidates([
        "two-column",
        "two-columns",
        "comparison",
        "media-text",
        "content",
      ]) ?? firstNonTitle()
    );
  }
  return (
    findByCandidates(["content", "body", "grid", "two-column"]) ??
    firstNonTitle()
  );
}

interface PlaceholderTextSlot {
  rect: Rect;
  fontSize?: number;
  fontFamily?: string;
  color?: string;
  textAlign?: "left" | "center" | "right";
  sampleText?: string;
}

function parseHexRgb(
  color: string | undefined,
): readonly [number, number, number] | null {
  if (!color) return null;
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i.exec(color.trim());
  if (!hex) return null;
  const d = hex[1];
  if (d.length === 3) {
    return [
      Number.parseInt(d[0] + d[0], 16),
      Number.parseInt(d[1] + d[1], 16),
      Number.parseInt(d[2] + d[2], 16),
    ];
  }
  if (d.length === 8 && Number.parseInt(d.slice(6, 8), 16) <= 2) {
    return null;
  }
  return [
    Number.parseInt(d.slice(0, 2), 16),
    Number.parseInt(d.slice(2, 4), 16),
    Number.parseInt(d.slice(4, 6), 16),
  ];
}

function isTransparentBackgroundColor(color: string | undefined): boolean {
  if (!color) return true;
  const normalized = color.trim().toLowerCase();
  if (
    normalized.length === 0 ||
    normalized === "transparent" ||
    normalized === "none" ||
    normalized === "--myoxus-palette-transparent"
  ) {
    return true;
  }
  const hex8 = /^#[0-9a-f]{6}([0-9a-f]{2})$/i.exec(normalized);
  if (hex8 && Number.parseInt(hex8[1], 16) <= 2) {
    return true;
  }
  return false;
}

function colorLuminance(rgb: readonly [number, number, number]): number {
  const [r, g, b] = rgb.map((c) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatioRgb(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): number {
  const la = colorLuminance(a);
  const lb = colorLuminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function ensureReadableColor(
  preferred: string,
  bgColor: string,
  minContrast = 4.5,
): string {
  const bgRgb = parseHexRgb(bgColor);
  if (!bgRgb) return preferred;
  const prefRgb = parseHexRgb(preferred);
  if (prefRgb && contrastRatioRgb(prefRgb, bgRgb) >= minContrast) {
    return preferred;
  }
  return colorLuminance(bgRgb) < 0.35 ? "#f8fafc" : "#0f172a";
}

function readSlotStyle(
  element: PresentationLayoutElementSnapshot,
): PlaceholderTextSlot {
  const [x, y, w, h] = element.relativeRect;
  const props = element.props;
  const fontSize =
    typeof props.fontSize === "number" && Number.isFinite(props.fontSize)
      ? props.fontSize
      : undefined;
  const fontFamily =
    typeof props.fontFamily === "string" && props.fontFamily.trim().length > 0
      ? props.fontFamily.trim()
      : undefined;
  const color =
    typeof props.color === "string" && props.color.trim().length > 0
      ? props.color.trim()
      : undefined;
  const align = props.textAlign;
  const textAlign =
    align === "left" || align === "center" || align === "right"
      ? align
      : undefined;
  const sampleText =
    element.text ??
    element.richChildren
      ?.map((child) => child.text ?? "")
      .join(" ")
      .trim();
  return {
    rect: { x, y, w, h },
    fontSize,
    fontFamily,
    color,
    textAlign,
    ...(sampleText ? { sampleText } : {}),
  };
}

function serializeTablePropsForTemplate(
  flatProps: Readonly<Record<string, unknown>>,
  tableCellDeltas?: Readonly<
    Record<string, readonly Record<string, unknown>[]>
  >,
): Record<string, unknown> {
  const nested: Record<string, unknown> = {};
  const setPath = (
    root: Record<string, unknown>,
    path: string,
    value: unknown,
  ) => {
    const parts = path.split(".");
    let cursor: Record<string, unknown> = root;
    for (let i = 0; i < parts.length - 1; i++) {
      const part = parts[i];
      if (
        !part ||
        part === "__proto__" ||
        part === "constructor" ||
        part === "prototype"
      ) {
        return;
      }
      const existing = Object.hasOwn(cursor, part) ? cursor[part] : undefined;
      if (
        !existing ||
        typeof existing !== "object" ||
        Array.isArray(existing)
      ) {
        cursor[part] = {};
      }
      cursor = cursor[part] as Record<string, unknown>;
    }
    const leaf = parts[parts.length - 1];
    if (
      !leaf ||
      leaf === "__proto__" ||
      leaf === "constructor" ||
      leaf === "prototype"
    ) {
      return;
    }
    cursor[leaf] = value;
  };
  for (const [key, value] of Object.entries(flatProps)) {
    if (key === "__proto__" || key === "constructor" || key === "prototype") {
      continue;
    }
    if (key.includes(".")) {
      setPath(nested, key, value);
    } else {
      nested[key] = value;
    }
  }
  const cells = nested.cells as
    Record<string, Record<string, unknown>> | undefined;
  if (cells && typeof cells === "object") {
    for (const [cellKey, cell] of Object.entries(cells)) {
      if (!cell || typeof cell !== "object") continue;
      const cellDelta = tableCellDeltas?.[cellKey];
      if (cellDelta && cellDelta.length > 0) {
        cell.text = {
          "$virgultum:internal:text$": true,
          delta: cellDelta.map((op) => ({ ...op })),
        };
      } else if (typeof cell.text === "string") {
        cell.text = {
          "$virgultum:internal:text$": true,
          delta: [{ insert: cell.text }],
        };
      }
    }
  }
  return nested;
}

const SUPPORTED_SURFACE_ELEMENT_TYPES = new Set([
  "brush",
  "connector",
  "group",
  "highlighter",
  "shape",
  "text",
]);

function normalizeTemplateBlockPropsForSnapshot(
  flavour: string,
  props: Record<string, unknown>,
): void {
  if (flavour === "myoxus:mermaid" || flavour === "affine:mermaid") {
    if (typeof props.source === "string") {
      props.source = {
        "$virgultum:internal:text$": true,
        delta: [{ insert: props.source }],
      };
    }
    if (typeof props.title === "string") {
      props.title = {
        "$virgultum:internal:text$": true,
        delta: [{ insert: props.title }],
      };
    }
    props.childElementIds = {};
  } else if (flavour === "myoxus:bpmn" || flavour === "affine:bpmn") {
    if (typeof props.title === "string") {
      props.title = {
        "$virgultum:internal:text$": true,
        delta: [{ insert: props.title }],
      };
    }
  } else if (flavour === "myoxus:callout" || flavour === "affine:callout") {
    if (typeof props.title === "string") {
      props.title = {
        "$virgultum:internal:text$": true,
        delta: [{ insert: props.title }],
      };
    }
  } else if (flavour === "myoxus:frame" || flavour === "affine:frame") {
    if (typeof props.title === "string") {
      props.title = {
        "$virgultum:internal:text$": true,
        delta: [{ insert: props.title }],
      };
    }
    if (typeof props.notes === "string") {
      props.notes = {
        "$virgultum:internal:text$": true,
        delta: [{ insert: props.notes }],
      };
    }
    props.childElementIds = {};
  }
}

function serializeRichChildSnapshot(
  child: NonNullable<PresentationLayoutElementSnapshot["richChildren"]>[number],
): SlideTemplateBlock {
  const baseProps =
    child.flavour === "myoxus:table"
      ? serializeTablePropsForTemplate(child.props, child.tableCellDeltas)
      : { ...child.props };
  if (child.delta && child.delta.length > 0) {
    baseProps.text = {
      "$virgultum:internal:text$": true,
      delta: child.delta.map((op) => ({ ...op })),
    };
  } else if (child.text !== undefined) {
    baseProps.text = {
      "$virgultum:internal:text$": true,
      delta: [{ insert: child.text }],
    };
  }
  normalizeTemplateBlockPropsForSnapshot(child.flavour, baseProps);
  return {
    type: "block",
    id: nanoid(),
    flavour: child.flavour,
    version: 1,
    props: baseProps,
    children: (child.children ?? []).map(serializeRichChildSnapshot),
  };
}

function isPageRootBlockFlavour(flavour: string): boolean {
  return flavour === "myoxus:note" || flavour === "affine:note";
}

function isSurfaceChildBlockFlavour(flavour: string): boolean {
  return (
    flavour === "myoxus:edgeless-text" ||
    flavour === "affine:edgeless-text" ||
    flavour === "myoxus:image" ||
    flavour === "affine:image" ||
    flavour === "myoxus:attachment" ||
    flavour === "affine:attachment" ||
    flavour === "myoxus:bookmark" ||
    flavour === "affine:bookmark" ||
    flavour === "myoxus:mermaid" ||
    flavour.startsWith("myoxus:embed-") ||
    flavour.startsWith("affine:embed-")
  );
}

function parseRawConnectorEndpoint(raw: unknown): {
  id?: string;
  position?: readonly [number, number];
} | null {
  if (!raw || typeof raw !== "object") return null;
  const rec = raw as Record<string, unknown>;
  const id =
    typeof rec.id === "string" && rec.id.trim().length > 0
      ? rec.id.trim()
      : undefined;
  let position: readonly [number, number] | undefined;
  if (
    Array.isArray(rec.position) &&
    rec.position.length >= 2 &&
    typeof rec.position[0] === "number" &&
    Number.isFinite(rec.position[0]) &&
    typeof rec.position[1] === "number" &&
    Number.isFinite(rec.position[1])
  ) {
    position = [rec.position[0], rec.position[1]];
  }
  if (!id && !position) return null;
  return { id, position };
}

function cloneMasterLayoutElementList(
  entries: ReadonlyArray<{
    readonly element: PresentationLayoutElementSnapshot;
    readonly index: string;
  }>,
  oldToNewIdMap: Map<string, string>,
  elements: Record<string, Record<string, unknown>>,
  surfaceChildren: SlideTemplateBlock[],
  pageChildren: SlideTemplateBlock[],
  childElementIds: Record<string, boolean>,
): void {
  const regularEntries: (typeof entries)[number][] = [];
  const connectorEntries: (typeof entries)[number][] = [];
  const groupEntries: (typeof entries)[number][] = [];

  for (const entry of entries) {
    if (
      entry.element.kind === "surface-element" &&
      entry.element.type === "group"
    ) {
      groupEntries.push(entry);
    } else if (
      entry.element.kind === "surface-element" &&
      entry.element.type === "connector"
    ) {
      connectorEntries.push(entry);
    } else {
      regularEntries.push(entry);
    }
  }

  const emittedTopIds: string[] = [];

  const emitSingle = (
    element: PresentationLayoutElementSnapshot,
    index: string,
  ): string | null => {
    const id = nanoid();
    const [x, y, w, h] = element.relativeRect;
    const xywh = serializeRect({ x, y, w, h });

    if (element.kind === "surface-element") {
      if (!SUPPORTED_SURFACE_ELEMENT_TYPES.has(element.type)) {
        return null;
      }
      if (element.type === "group") {
        const remappedChildren: Record<string, boolean> = {};
        for (const oldChildId of element.groupChildIds ?? []) {
          const newChildId = oldToNewIdMap.get(oldChildId);
          if (newChildId) {
            remappedChildren[newChildId] = true;
          }
        }
        if (Object.keys(remappedChildren).length === 0) {
          return null;
        }
        const record: Record<string, unknown> = {
          ...element.props,
          id,
          type: "group",
          index,
          seed: Math.floor(Math.random() * 1_000_000_000) + 1,
          children: {
            "myoxus:surface:ymap": true,
            json: remappedChildren,
          },
          ...(element.deckRole ? { deckRole: element.deckRole } : {}),
          ...(element.morphKey ? { morphKey: element.morphKey } : {}),
        };
        delete record.xywh;
        if (typeof record.title === "string") {
          record.title = {
            "myoxus:surface:text": true,
            delta: [{ insert: record.title }],
          };
        }
        elements[id] = record;
        oldToNewIdMap.set(element.id, id);
        emittedTopIds.push(id);
        return id;
      }

      const record: Record<string, unknown> = {
        ...element.props,
        id,
        type: element.type,
        index,
        seed: Math.floor(Math.random() * 1_000_000_000) + 1,
        xywh,
        ...(element.deckRole ? { deckRole: element.deckRole } : {}),
        ...(element.morphKey ? { morphKey: element.morphKey } : {}),
      };
      if (element.type === "connector") {
        const mapEndpoint = (
          oldId: string | undefined,
          pos: readonly [number, number] | undefined,
        ): Record<string, unknown> | null => {
          if (oldId) {
            const remapped = oldToNewIdMap.get(oldId);
            if (!remapped) {
              // Bound positions are normalized `[0..1, 0..1]` element-relative
              // ratios, never slide coordinates; drop dangling bound connectors.
              return null;
            }
            return {
              id: remapped,
              ...(pos ? { position: [pos[0], pos[1]] } : {}),
            };
          }
          if (pos) {
            return { position: [pos[0], pos[1]] };
          }
          return null;
        };
        const ep = element.connectorEndpoints;
        const sourceRaw = ep
          ? { id: ep.sourceId, position: ep.sourcePosition }
          : parseRawConnectorEndpoint(record.source);
        const targetRaw = ep
          ? { id: ep.targetId, position: ep.targetPosition }
          : parseRawConnectorEndpoint(record.target);
        const source = sourceRaw
          ? mapEndpoint(sourceRaw.id, sourceRaw.position)
          : null;
        const target = targetRaw
          ? mapEndpoint(targetRaw.id, targetRaw.position)
          : null;
        if (!source || !target) return null;
        record.source = source;
        record.target = target;
      }
      if (element.delta && element.delta.length > 0) {
        record.text = {
          "myoxus:surface:text": true,
          delta: element.delta.map((op) => ({ ...op })),
        };
      } else if (element.text !== undefined) {
        record.text = {
          "myoxus:surface:text": true,
          delta: [{ insert: element.text }],
        };
      }
      elements[id] = record;
      oldToNewIdMap.set(element.id, id);
      emittedTopIds.push(id);
      return id;
    }

    const targetList = isPageRootBlockFlavour(element.type)
      ? pageChildren
      : isSurfaceChildBlockFlavour(element.type)
        ? surfaceChildren
        : null;
    if (!targetList) return null;

    const children = (element.richChildren ?? []).map(
      serializeRichChildSnapshot,
    );
    const blockProps: Record<string, unknown> = {
      ...element.props,
      index,
      xywh,
      ...(element.deckRole ? { deckRole: element.deckRole } : {}),
      ...(element.morphKey ? { morphKey: element.morphKey } : {}),
    };
    normalizeTemplateBlockPropsForSnapshot(element.type, blockProps);
    targetList.push({
      type: "block",
      id,
      flavour: element.type,
      version: 1,
      props: blockProps,
      children,
    });
    oldToNewIdMap.set(element.id, id);
    emittedTopIds.push(id);
    return id;
  };

  for (const entry of regularEntries) {
    emitSingle(entry.element, entry.index);
  }

  // Unified bottom-up DFS over groups and connectors so both connectors inside
  // groups AND connectors attached to groups resolve their remapped targets.
  type EntryItem = (typeof entries)[number];
  const dependentByOldId = new Map<string, EntryItem>();
  for (const entry of connectorEntries) {
    dependentByOldId.set(entry.element.id, entry);
  }
  for (const entry of groupEntries) {
    dependentByOldId.set(entry.element.id, entry);
  }
  const orderedDependents: EntryItem[] = [];
  const visitedDeps = new Set<string>();
  const visitingDeps = new Set<string>();
  const visitDependent = (entry: EntryItem) => {
    const id = entry.element.id;
    if (visitedDeps.has(id) || visitingDeps.has(id)) return;
    visitingDeps.add(id);
    if (entry.element.type === "group") {
      for (const childOldId of entry.element.groupChildIds ?? []) {
        const dep = dependentByOldId.get(childOldId);
        if (dep) visitDependent(dep);
      }
    } else if (entry.element.type === "connector") {
      const ep = entry.element.connectorEndpoints;
      const sourceId =
        ep?.sourceId ??
        parseRawConnectorEndpoint(entry.element.props.source)?.id;
      const targetId =
        ep?.targetId ??
        parseRawConnectorEndpoint(entry.element.props.target)?.id;
      if (sourceId) {
        const dep = dependentByOldId.get(sourceId);
        if (dep) visitDependent(dep);
      }
      if (targetId) {
        const dep = dependentByOldId.get(targetId);
        if (dep) visitDependent(dep);
      }
    }
    visitingDeps.delete(id);
    visitedDeps.add(id);
    orderedDependents.push(entry);
  };
  for (const entry of connectorEntries) {
    visitDependent(entry);
  }
  for (const entry of groupEntries) {
    visitDependent(entry);
  }

  const groupedNewChildIds = new Set<string>();
  for (const entry of orderedDependents) {
    const createdId = emitSingle(entry.element, entry.index);
    if (createdId && entry.element.type === "group") {
      for (const oldChildId of entry.element.groupChildIds ?? []) {
        const newChildId = oldToNewIdMap.get(oldChildId);
        if (newChildId) {
          groupedNewChildIds.add(newChildId);
          delete childElementIds[newChildId];
        }
      }
    }
  }

  for (const id of emittedTopIds) {
    if (!groupedNewChildIds.has(id)) {
      childElementIds[id] = true;
    }
  }
}

async function buildTemplateBackedSlide(
  spec: SlideSpec,
  templatePayload: PresentationTemplateApplyPayload,
  presentationIndex?: string,
): Promise<BuiltSlide> {
  const sections = spec.sections.slice(0, 4);
  const deckMeta = templatePayload.deckMeta;
  const theme = deckMeta.theme;

  // Probe cover / single-section photo early so single-section slides can pick
  // a `media-text` layout when an image is actually available.
  let leadPhotoUrl: string | null = null;
  if (spec.isCover && sections[0]) {
    leadPhotoUrl = await resolveSectionPhoto(sections[0].keywords, {
      x: 0,
      y: 0,
      w: 700,
      h: 800,
    });
  } else if (!spec.isCover && sections.length === 1 && sections[0]) {
    leadPhotoUrl = await resolveSectionPhoto(sections[0].keywords, {
      x: 0,
      y: 0,
      w: 700,
      h: 620,
    });
  }

  const layout = selectLayoutForSlideSpec(
    spec,
    templatePayload.layouts,
    Boolean(leadPhotoUrl),
  );
  const slideW =
    layout.width > 0 ? layout.width : (deckMeta.slideSize?.width ?? SLIDE_W);
  const slideH =
    layout.height > 0 ? layout.height : (deckMeta.slideSize?.height ?? SLIDE_H);
  const scale = Math.min(slideW / SLIDE_W, slideH / SLIDE_H);
  const scaledFont = (base: number) => Math.max(14, Math.round(base * scale));

  const marginX = Math.round(slideW * 0.06);
  const marginY = Math.round(slideH * 0.08);
  const frameBg = layout.background ?? theme?.backgroundColor ?? FRAME_BG;
  const effectiveContrastBg = !isTransparentBackgroundColor(frameBg)
    ? frameBg
    : !isTransparentBackgroundColor(theme?.backgroundColor)
      ? (theme?.backgroundColor as string)
      : FRAME_BG;
  const headingColor = ensureReadableColor(
    theme?.primaryColor || theme?.textColor || TEXT_COLOR,
    effectiveContrastBg,
  );
  const bodyColor = ensureReadableColor(
    theme?.textColor || TEXT_COLOR,
    effectiveContrastBg,
  );
  const headingFont = resolveCanvasFontFamily(
    theme?.headingFont ?? theme?.bodyFont,
  );
  const bodyFont = resolveCanvasFontFamily(
    theme?.bodyFont ?? theme?.headingFont,
  );

  const elements: Record<string, Record<string, unknown>> = {};
  const surfaceChildren: SlideTemplateBlock[] = [];
  const pageChildren: SlideTemplateBlock[] = [];
  const childElementIds: Record<string, boolean> = {};
  const images: SlideAsset[] = [];

  let masterBackdropSeq = 0;
  let masterChromeSeq = 0;
  let contentSeq = 0;
  let slideNumSeq = 0;

  // 1. Preserve master-backdrop and master-chrome elements (including transitive
  //    group descendants whose members lack redundant per-child `deckRole`).
  const elementById = new Map(layout.elements.map((el) => [el.id, el]));
  const collectMasterBucket = (
    predicate: (el: PresentationLayoutElementSnapshot) => boolean,
    excludeIds?: ReadonlySet<string>,
  ): {
    elements: PresentationLayoutElementSnapshot[];
    ids: Set<string>;
  } => {
    const ids = new Set<string>();
    const expand = (id: string) => {
      if (ids.has(id) || excludeIds?.has(id)) return;
      const entry = elementById.get(id);
      if (!entry) return;
      ids.add(id);
      for (const childId of entry.groupChildIds ?? []) {
        expand(childId);
      }
    };
    for (const el of layout.elements) {
      if (predicate(el)) {
        expand(el.id);
      }
    }
    return {
      elements: layout.elements.filter((el) => ids.has(el.id)),
      ids,
    };
  };

  const backdropBucket = collectMasterBucket(
    (el) => el.deckRole === "master-backdrop",
  );
  const chromeBucket = collectMasterBucket(
    (el) => el.deckRole === "master-chrome",
    backdropBucket.ids,
  );
  const underlayIds = new Set([...backdropBucket.ids, ...chromeBucket.ids]);
  const underlayElements = layout.elements.filter((el) =>
    underlayIds.has(el.id),
  );
  const overlayBucket = collectMasterBucket(
    (el) => el.deckRole === "slide-number",
    underlayIds,
  );
  const allMasterIds = new Set([...underlayIds, ...overlayBucket.ids]);

  const masterEntries: Array<{
    element: PresentationLayoutElementSnapshot;
    index: string;
  }> = [];
  const placeholderTextSlots: PlaceholderTextSlot[] = [];
  const masterChromeRects: Rect[] = [];
  let mediaSlot: Rect | null = null;
  const masterOldToNewIdMap = new Map<string, string>();

  for (const el of underlayElements) {
    if (backdropBucket.ids.has(el.id) && el.deckRole !== "master-chrome") {
      masterEntries.push({
        element: el,
        index: `a0${String(masterBackdropSeq++).padStart(3, "0")}`,
      });
    } else {
      if (el.kind === "surface-element" && el.type === "shape") {
        const [rx, ry, rw, rh] = el.relativeRect;
        if (rw >= slideW * 0.25 && rh >= slideH * 0.3) {
          masterChromeRects.push({ x: rx, y: ry, w: rw, h: rh });
        }
      }
      masterEntries.push({
        element: el,
        index: `a1${String(masterChromeSeq++).padStart(3, "0")}`,
      });
    }
  }

  for (const el of overlayBucket.elements) {
    masterEntries.push({
      element: el,
      index: `z0${String(slideNumSeq++).padStart(3, "0")}`,
    });
  }

  for (const el of layout.elements) {
    if (allMasterIds.has(el.id) || isMasterElement(el)) continue;
    if (
      (el.kind === "surface-element" && el.type === "text") ||
      (el.kind === "block" && el.type === "myoxus:edgeless-text")
    ) {
      placeholderTextSlots.push(readSlotStyle(el));
    } else if (
      !mediaSlot &&
      el.kind === "block" &&
      el.type === "myoxus:image"
    ) {
      const [x, y, w, h] = el.relativeRect;
      mediaSlot = { x, y, w, h };
    }
  }

  // Clone backdrop, chrome, and live `slide-number` overlay in one unified pass
  // with pre-assigned bucket indices (`a0... < a1... < content < z0...`) so
  // cross-bucket connectors and groups resolve cleanly without dropping edges.
  cloneMasterLayoutElementList(
    masterEntries,
    masterOldToNewIdMap,
    elements,
    surfaceChildren,
    pageChildren,
    childElementIds,
  );

  placeholderTextSlots.sort(
    (a, b) => a.rect.y - b.rect.y || a.rect.x - b.rect.x,
  );
  const titleSlot = placeholderTextSlots[0];
  let bodySlots = placeholderTextSlots.slice(1);

  // Detect media-box placeholder on media-text layouts (a large master-chrome card
  // paired with a visual/media prompt text slot) so photos sit inside the media frame
  // rather than colliding with the adjacent caption/body text slot.
  if (!mediaSlot && leadPhotoUrl) {
    const mediaTextIdx = bodySlots.findIndex(
      (slot) =>
        slot.sampleText &&
        /\b(visual|diagram|chart|image|photo|media|picture|graphic)\b/i.test(
          slot.sampleText,
        ),
    );
    if (mediaTextIdx !== -1) {
      const mediaTextSlot = bodySlots[mediaTextIdx]!;
      const enclosingCard = masterChromeRects.find(
        (card) =>
          mediaTextSlot.rect.x >= card.x - 16 &&
          mediaTextSlot.rect.y >= card.y - 16 &&
          mediaTextSlot.rect.x + mediaTextSlot.rect.w <= card.x + card.w + 16 &&
          mediaTextSlot.rect.y + mediaTextSlot.rect.h <= card.y + card.h + 16,
      );
      mediaSlot = enclosingCard ?? mediaTextSlot.rect;
      bodySlots = bodySlots.filter((_, idx) => idx !== mediaTextIdx);
    } else if (
      (layout.role.toLowerCase().includes("media") ||
        layout.id.toLowerCase().includes("media")) &&
      masterChromeRects.length > 0
    ) {
      // Pick the largest master-chrome card that does not overlap the first body slot.
      const primaryBody = bodySlots[0]?.rect;
      const nonOverlappingCard = masterChromeRects
        .filter((card) => {
          if (!primaryBody) return true;
          const overlapW = Math.max(
            0,
            Math.min(card.x + card.w, primaryBody.x + primaryBody.w) -
              Math.max(card.x, primaryBody.x),
          );
          const overlapH = Math.max(
            0,
            Math.min(card.y + card.h, primaryBody.y + primaryBody.h) -
              Math.max(card.y, primaryBody.y),
          );
          return overlapW * overlapH < card.w * card.h * 0.25;
        })
        .sort((a, b) => b.w * b.h - a.w * a.h)[0];
      if (nonOverlappingCard) {
        mediaSlot = nonOverlappingCard;
      }
    }
  }

  const nextContentIndex = () => `b${String(contentSeq++).padStart(3, "0")}`;

  const addText = (
    text: string,
    rect: Rect,
    fontSize: number,
    fontWeight: "400" | "600" | "700" = "400",
    slot?: PlaceholderTextSlot,
    isHeading = false,
  ) => {
    const trimmed = text.trim();
    if (!trimmed) return;
    const id = nanoid();
    elements[id] = createTextElement(
      id,
      nextContentIndex(),
      trimmed,
      rect,
      slot?.fontSize ?? fontSize,
      fontWeight,
      {
        color: slot?.color ?? (isHeading ? headingColor : bodyColor),
        fontFamily: slot?.fontFamily ?? (isHeading ? headingFont : bodyFont),
        textAlign: slot?.textAlign ?? "left",
      },
    );
    childElementIds[id] = true;
  };

  const addImage = (url: string, rect: Rect) => {
    const id = nanoid();
    const sourceId = nanoid();
    surfaceChildren.push(
      createImageBlock(id, sourceId, nextContentIndex(), rect),
    );
    childElementIds[id] = true;
    images.push({ id: sourceId, url });
  };

  // 2. Populate AI content into matching layout slots.
  const clampRectAgainstMedia = (rect: Rect, mediaRect: Rect | null): Rect => {
    if (!mediaRect) return rect;
    const gap = Math.round(slideW * 0.03);
    const overlapsY =
      rect.y < mediaRect.y + mediaRect.h && rect.y + rect.h > mediaRect.y;
    if (!overlapsY) return rect;
    // Media on right -> clamp text right edge before media left edge.
    if (mediaRect.x > rect.x && rect.x + rect.w > mediaRect.x - gap) {
      return {
        ...rect,
        w: Math.max(Math.round(slideW * 0.28), mediaRect.x - gap - rect.x),
      };
    }
    // Media on left -> push text right of media right edge.
    if (
      mediaRect.x <= rect.x + rect.w &&
      mediaRect.x + mediaRect.w + gap > rect.x &&
      mediaRect.x + mediaRect.w < slideW * 0.72
    ) {
      const nextX = mediaRect.x + mediaRect.w + gap;
      return {
        ...rect,
        x: nextX,
        w: Math.max(Math.round(slideW * 0.25), slideW - marginX - nextX),
      };
    }
    return rect;
  };

  if (spec.isCover) {
    const lead = sections[0];
    const coverPhotoRect: Rect | null = leadPhotoUrl
      ? (mediaSlot ?? {
          x: Math.round(slideW * 0.58),
          y: Math.round(slideH * 0.14),
          w: Math.round(slideW * 0.36),
          h: Math.round(slideH * 0.72),
        })
      : null;
    if (leadPhotoUrl && coverPhotoRect) {
      addImage(leadPhotoUrl, coverPhotoRect);
    }
    const defaultTitleW = leadPhotoUrl
      ? Math.round(slideW * 0.48)
      : slideW - marginX * 2;
    const rawCoverTitleRect = titleSlot?.rect ?? {
      x: marginX,
      y: Math.round(slideH * 0.28),
      w: defaultTitleW,
      h: Math.round(slideH * 0.22),
    };
    addText(
      lead?.title || spec.title,
      clampRectAgainstMedia(rawCoverTitleRect, coverPhotoRect),
      scaledFont(76),
      "700",
      titleSlot,
      true,
    );
    if (lead?.content) {
      const rawCoverBodyRect = bodySlots[0]?.rect ?? {
        x: marginX,
        y: Math.round(slideH * 0.54),
        w: defaultTitleW,
        h: Math.round(slideH * 0.24),
      };
      addText(
        lead.content,
        clampRectAgainstMedia(rawCoverBodyRect, coverPhotoRect),
        scaledFont(32),
        "400",
        bodySlots[0],
        false,
      );
    }
  } else {
    addText(
      spec.title,
      titleSlot?.rect ?? {
        x: marginX,
        y: marginY,
        w: slideW - marginX * 2,
        h: Math.round(slideH * 0.11),
      },
      scaledFont(52),
      "700",
      titleSlot,
      true,
    );

    const contentTop = titleSlot
      ? Math.round(titleSlot.rect.y + titleSlot.rect.h + slideH * 0.04)
      : Math.round(slideH * 0.22);
    const contentWidth = slideW - marginX * 2;
    const contentHeight = Math.max(
      Math.round(slideH * 0.3),
      slideH - contentTop - marginY,
    );

    if (sections.length === 1 && sections[0]) {
      const s = sections[0];
      const existingBodyRect = bodySlots[0]?.rect;
      let resolvedPhotoRect: Rect | null = null;
      if (leadPhotoUrl) {
        if (mediaSlot) {
          resolvedPhotoRect = mediaSlot;
        } else if (
          existingBodyRect &&
          existingBodyRect.x + existingBodyRect.w / 2 > slideW * 0.5
        ) {
          // Body text sits on the right half -> place fallback photo on the left half.
          resolvedPhotoRect = {
            x: marginX,
            y: contentTop,
            w: Math.max(
              Math.round(slideW * 0.32),
              existingBodyRect.x - marginX - Math.round(slideW * 0.03),
            ),
            h: contentHeight,
          };
        } else {
          resolvedPhotoRect = {
            x: Math.round(slideW * 0.56),
            y: contentTop,
            w: Math.round(slideW * 0.38),
            h: contentHeight,
          };
        }
        addImage(leadPhotoUrl, resolvedPhotoRect);
      }
      const primaryRect = clampRectAgainstMedia(
        existingBodyRect ?? {
          x: marginX,
          y: contentTop,
          w: leadPhotoUrl ? Math.round(slideW * 0.46) : contentWidth,
          h: contentHeight,
        },
        resolvedPhotoRect,
      );
      const sectionHeadingH = Math.min(
        Math.round(primaryRect.h * 0.28),
        Math.round(slideH * 0.09),
      );
      addText(
        s.title,
        {
          x: primaryRect.x,
          y: primaryRect.y,
          w: primaryRect.w,
          h: sectionHeadingH,
        },
        scaledFont(36),
        "600",
        undefined,
        true,
      );
      addText(
        s.content,
        {
          x: primaryRect.x,
          y: primaryRect.y + sectionHeadingH + Math.round(slideH * 0.015),
          w: primaryRect.w,
          h: Math.max(
            Math.round(slideH * 0.15),
            primaryRect.h - sectionHeadingH - Math.round(slideH * 0.015),
          ),
        },
        scaledFont(26),
        "400",
        bodySlots[0],
        false,
      );
    } else if (sections.length === 2 && bodySlots.length >= 2) {
      sections.forEach((section, idx) => {
        const slot = bodySlots[idx]!;
        const headingH = Math.min(
          Math.round(slot.rect.h * 0.25),
          Math.round(slideH * 0.08),
        );
        addText(
          section.title,
          { x: slot.rect.x, y: slot.rect.y, w: slot.rect.w, h: headingH },
          scaledFont(32),
          "600",
          undefined,
          true,
        );
        addText(
          section.content,
          {
            x: slot.rect.x,
            y: slot.rect.y + headingH + Math.round(slideH * 0.015),
            w: slot.rect.w,
            h: Math.max(
              Math.round(slideH * 0.14),
              slot.rect.h - headingH - Math.round(slideH * 0.015),
            ),
          },
          scaledFont(24),
          "400",
          slot,
          false,
        );
      });
    } else if (sections.length === 2 || sections.length === 3) {
      const gap = Math.round(slideW * 0.03);
      const colW = Math.floor(
        (contentWidth - gap * (sections.length - 1)) / sections.length,
      );
      const headingH = Math.round(slideH * 0.075);
      sections.forEach((section, idx) => {
        const x = marginX + idx * (colW + gap);
        addText(
          section.title,
          { x, y: contentTop, w: colW, h: headingH },
          scaledFont(32),
          "600",
          undefined,
          true,
        );
        addText(
          section.content,
          {
            x,
            y: contentTop + headingH + Math.round(slideH * 0.015),
            w: colW,
            h: Math.max(
              Math.round(slideH * 0.18),
              contentHeight - headingH - Math.round(slideH * 0.015),
            ),
          },
          scaledFont(24),
          "400",
          bodySlots[idx],
          false,
        );
      });
    } else if (sections.length >= 4) {
      const gapX = Math.round(slideW * 0.035);
      const gapY = Math.round(slideH * 0.045);
      const cellW = Math.floor((contentWidth - gapX) / 2);
      const cellH = Math.floor((contentHeight - gapY) / 2);
      const headingH = Math.round(slideH * 0.065);
      sections.forEach((section, idx) => {
        const col = idx % 2;
        const row = Math.floor(idx / 2);
        const x = marginX + col * (cellW + gapX);
        const y = contentTop + row * (cellH + gapY);
        addText(
          section.title,
          { x, y, w: cellW, h: headingH },
          scaledFont(28),
          "600",
          undefined,
          true,
        );
        addText(
          section.content,
          {
            x,
            y: y + headingH + Math.round(slideH * 0.012),
            w: cellW,
            h: Math.max(
              Math.round(slideH * 0.1),
              cellH - headingH - Math.round(slideH * 0.012),
            ),
          },
          scaledFont(22),
          "400",
          undefined,
          false,
        );
      });
    }
  }

  const frameBlock: SlideTemplateBlock = {
    type: "block",
    id: nanoid(),
    flavour: "myoxus:frame",
    version: 1,
    props: {
      title: {
        "$virgultum:internal:text$": true,
        delta: [{ insert: spec.title || layout.title || "Slide" }],
      },
      background: frameBg,
      xywh: serializeRect({ x: 0, y: 0, w: slideW, h: slideH }),
      index: "Zz",
      slideLayout: layout.id,
      ...(deckMeta.defaultTransition
        ? { transition: { ...deckMeta.defaultTransition } }
        : {}),
      ...(presentationIndex ? { presentationIndex } : {}),
      childElementIds,
    },
    children: [],
  };
  surfaceChildren.push(frameBlock);

  const content: SlideTemplatePayload = {
    type: "page",
    meta: {
      id: `slide:${nanoid()}`,
      title: spec.title,
      createDate: Date.now(),
      tags: [],
    },
    blocks: {
      type: "block",
      id: nanoid(),
      flavour: "myoxus:page",
      version: 2,
      props: {
        title: {
          "$virgultum:internal:text$": true,
          delta: [],
        },
      },
      children: [
        {
          type: "block",
          id: nanoid(),
          flavour: "myoxus:surface",
          version: 5,
          props: { elements },
          children: surfaceChildren,
        },
        ...pageChildren,
      ],
    },
  };

  return { content, images };
}

function backgroundForSectionCount(count: number): string {
  if (count >= 4) return SLIDE_BACKGROUND_URLS.fourSections;
  if (count === 3) return SLIDE_BACKGROUND_URLS.threeSections;
  return SLIDE_BACKGROUND_URLS.twoSections;
}

/**
 * Programmatically builds a single Virgultum canvas slide frame snapshot.
 * When a `templatePayload` from a bound or workspace-default external
 * `presentationTemplate` is supplied, materializes onto a matching template
 * layout inheriting master `deckRole` chrome, theme typography/colors, live
 * slide numbers, and `defaultTransition`. Otherwise falls back cleanly to the
 * built-in programmatic slide builder.
 */
export async function buildSlideTemplate(
  spec: SlideSpec,
  presentationIndex?: string,
  templatePayload?: PresentationTemplateApplyPayload | null,
): Promise<BuiltSlide> {
  if (templatePayload && templatePayload.layouts.length > 0) {
    return buildTemplateBackedSlide(spec, templatePayload, presentationIndex);
  }
  const sections = spec.sections.slice(0, 4);
  const elements: Record<string, Record<string, unknown>> = {};
  const surfaceChildren: SlideTemplateBlock[] = [];
  const childElementIds: Record<string, boolean> = {};
  const images: SlideAsset[] = [];

  let zOrder = 1;
  const nextIndex = () => `a${zOrder++}`;

  const addText = (
    text: string,
    rect: Rect,
    fontSize: number,
    fontWeight: "400" | "600" | "700" = "400",
  ) => {
    const trimmed = text.trim();
    if (!trimmed) return;
    const id = nanoid();
    elements[id] = createTextElement(
      id,
      nextIndex(),
      trimmed,
      rect,
      fontSize,
      fontWeight,
    );
    childElementIds[id] = true;
  };

  const addImage = (url: string, rect: Rect, indexOverride?: string) => {
    const id = nanoid();
    const sourceId = nanoid();
    surfaceChildren.push(
      createImageBlock(id, sourceId, indexOverride ?? nextIndex(), rect),
    );
    childElementIds[id] = true;
    images.push({ id: sourceId, url });
  };

  // Always place the local SVG background at the bottom of the frame.
  addImage(
    backgroundForSectionCount(sections.length),
    { x: 0, y: 0, w: SLIDE_W, h: SLIDE_H },
    "a0",
  );

  if (spec.isCover) {
    const lead = sections[0];
    const heroRect: Rect = { x: 1120, y: 140, w: 700, h: 800 };
    const heroUrl = lead
      ? await resolveSectionPhoto(lead.keywords, heroRect)
      : null;
    if (heroUrl) {
      addImage(heroUrl, heroRect);
    }
    const textWidth = heroUrl ? 960 : SLIDE_W - MARGIN_X * 2;
    addText(
      lead?.title || spec.title,
      { x: MARGIN_X, y: 260, w: textWidth, h: 240 },
      96,
      "700",
    );
    if (lead?.content) {
      addText(
        lead.content,
        { x: MARGIN_X, y: 540, w: textWidth, h: 280 },
        36,
        "400",
      );
    }
  } else {
    // Slide title banner
    addText(
      spec.title,
      { x: MARGIN_X, y: MARGIN_Y, w: SLIDE_W - MARGIN_X * 2, h: 110 },
      64,
      "700",
    );

    const contentTop = 230;
    const contentWidth = SLIDE_W - MARGIN_X * 2;
    const contentHeight = SLIDE_H - contentTop - MARGIN_Y;
    const count = Math.max(1, sections.length);

    if (count === 1) {
      const s = sections[0];
      if (s) {
        const photoRect: Rect = {
          x: MARGIN_X + 1020,
          y: contentTop,
          w: contentWidth - 1020,
          h: contentHeight,
        };
        const photoUrl = await resolveSectionPhoto(s.keywords, photoRect);
        if (photoUrl) addImage(photoUrl, photoRect);
        const colW = photoUrl ? 960 : contentWidth;
        addText(
          s.title,
          { x: MARGIN_X, y: contentTop, w: colW, h: 90 },
          44,
          "600",
        );
        addText(
          s.content,
          { x: MARGIN_X, y: contentTop + 110, w: colW, h: contentHeight - 110 },
          30,
          "400",
        );
      }
    } else if (count === 2 || count === 3) {
      const gap = 56;
      const colW = Math.floor((contentWidth - gap * (count - 1)) / count);
      const photoUrls = await Promise.all(
        sections.map((section, idx) =>
          resolveSectionPhoto(section.keywords, {
            x: MARGIN_X + idx * (colW + gap),
            y: contentTop,
            w: colW,
            h: 320,
          }),
        ),
      );

      sections.forEach((section, idx) => {
        const x = MARGIN_X + idx * (colW + gap);
        const photoUrl = photoUrls[idx];
        let cursorY = contentTop;
        if (photoUrl) {
          addImage(photoUrl, { x, y: cursorY, w: colW, h: 320 });
          cursorY += 352;
        }
        addText(section.title, { x, y: cursorY, w: colW, h: 72 }, 36, "600");
        cursorY += 84;
        addText(
          section.content,
          {
            x,
            y: cursorY,
            w: colW,
            h: Math.max(180, SLIDE_H - MARGIN_Y - cursorY),
          },
          26,
          "400",
        );
      });
    } else {
      // 4-section 2x2 grid
      const gapX = 64;
      const gapY = 48;
      const cellW = Math.floor((contentWidth - gapX) / 2);
      const cellH = Math.floor((contentHeight - gapY) / 2);

      sections.forEach((section, idx) => {
        const col = idx % 2;
        const row = Math.floor(idx / 2);
        const x = MARGIN_X + col * (cellW + gapX);
        const y = contentTop + row * (cellH + gapY);
        addText(section.title, { x, y, w: cellW, h: 64 }, 34, "600");
        addText(
          section.content,
          { x, y: y + 76, w: cellW, h: cellH - 76 },
          24,
          "400",
        );
      });
    }
  }

  const frameBlock: SlideTemplateBlock = {
    type: "block",
    id: nanoid(),
    flavour: "myoxus:frame",
    version: 1,
    props: {
      title: {
        "$virgultum:internal:text$": true,
        delta: [{ insert: spec.title || "Slide" }],
      },
      background: FRAME_BG,
      xywh: serializeRect({
        x: -FRAME_PAD,
        y: -FRAME_PAD,
        w: SLIDE_W + FRAME_PAD * 2,
        h: SLIDE_H + FRAME_PAD * 2,
      }),
      index: "Zz",
      ...(presentationIndex ? { presentationIndex } : {}),
      childElementIds,
    },
    children: [],
  };
  surfaceChildren.push(frameBlock);

  const content: SlideTemplatePayload = {
    type: "page",
    meta: {
      id: `slide:${nanoid()}`,
      title: spec.title,
      createDate: Date.now(),
      tags: [],
    },
    blocks: {
      type: "block",
      id: nanoid(),
      flavour: "myoxus:page",
      version: 2,
      props: {
        title: {
          "$virgultum:internal:text$": true,
          delta: [],
        },
      },
      children: [
        {
          type: "block",
          id: nanoid(),
          flavour: "myoxus:surface",
          version: 5,
          props: { elements },
          children: surfaceChildren,
        },
      ],
    },
  };

  return { content, images };
}

/**
 * Parses typed AI presentation output into ordered Virgultum canvas slide
 * frames inside `host` with sequential `presentationIndex` keys, clean undo
 * capture, viewport focus on Slide 1, and selection of the inserted deck.
 */
export function createSlideDeckBuilder(
  host: EditorHost,
  sourceHost: EditorHost = host,
  options?: SlideDeckBuilderOptions,
) {
  const gfx = host.std.get(GfxControllerIdentifier);
  const contents: SlideTemplatePayload[] = [];
  const allImages: SlideAsset[][] = [];
  const insertedFrameIds: string[] = [];
  const root = host.store.root;
  const resolvePresentationTemplate =
    options?.resolvePresentationTemplate ?? AIProvider.presentationTemplate;

  const ensureDestination = () => {
    if (
      !host.isConnected ||
      !sourceHost.isConnected ||
      host.store.readonly ||
      !root ||
      host.store.root !== root
    ) {
      throw new Error("Slide deck insertion destination unavailable");
    }
  };

  const resolveLastPresentationIndex = (): string | null => {
    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    if (frameManager) {
      frameManager.refreshLegacyFrameOrder();
      let last: string | null = null;
      for (const frame of frameManager.frames) {
        if (frame.props.presentationIndex) {
          last = frame.props.presentationIndex;
        }
      }
      return last;
    }

    const frames = host.store
      .getBlocksByFlavour("myoxus:frame")
      .map((entry) => entry.model as FrameBlockModel)
      .sort(EdgelessFrameManager.framePresentationComparator);
    let last: string | null = null;
    for (const frame of frames) {
      if (frame.props.presentationIndex) {
        last = frame.props.presentationIndex;
      }
    }
    return last;
  };

  const resolveActiveTemplate =
    async (): Promise<ResolvedPresentationTemplate | null> => {
      if (!resolvePresentationTemplate) return null;
      const surfaceModel = host.store.getBlocksByFlavour("myoxus:surface")[0]
        ?.model as
        { props?: { presentationDeckMeta?: PresentationDeckMeta } } | undefined;
      const boundTemplateId =
        surfaceModel?.props?.presentationDeckMeta?.templateId ?? null;
      try {
        const resolved = await resolvePresentationTemplate(boundTemplateId);
        if (!resolved || resolved.applyPayload.layouts.length === 0) {
          return null;
        }
        return resolved;
      } catch {
        // Offline/local workspaces or unavailable registries degrade cleanly to
        // the built-in programmatic slide builder.
        return null;
      }
    };

  return {
    process: async (answer: string) => {
      ensureDestination();
      const parsedSlides = parseSlideDeckOutline(answer);
      if (parsedSlides.length === 0) {
        throw new Error("No valid slides to insert");
      }

      const resolvedTemplate = await resolveActiveTemplate();
      ensureDestination();

      let anchorKey = resolveLastPresentationIndex();
      host.store.captureSync();

      if (resolvedTemplate) {
        const surfaceBlock =
          host.store.getBlocksByFlavour("myoxus:surface")[0]?.model;
        const currentDeckMeta = (
          surfaceBlock as
            | { props?: { presentationDeckMeta?: PresentationDeckMeta } }
            | undefined
        )?.props?.presentationDeckMeta;
        if (surfaceBlock && !currentDeckMeta) {
          host.store.updateBlock(surfaceBlock, {
            presentationDeckMeta: resolvedTemplate.applyPayload.deckMeta,
          });
        }
      }

      for (const spec of parsedSlides) {
        ensureDestination();
        const presentationIndex = generateKeyBetweenV2(anchorKey, null);
        anchorKey = presentationIndex;

        const beforeFrameIds = new Set(
          host.store.getBlocksByFlavour("myoxus:frame").map((b) => b.id),
        );

        const job = createTemplateJob(host.std, "template");
        using transformer = job.job;
        const { images, content } = await buildSlideTemplate(
          spec,
          presentationIndex,
          resolvedTemplate?.applyPayload ?? null,
        );

        if (resolvedTemplate?.assets.length) {
          for (const asset of resolvedTemplate.assets) {
            transformer.assets.set(asset.key, asset.blob);
          }
        }

        if (images.length) {
          const failedAssetIds = new Set<string>();
          await Promise.all(
            images.map(async ({ id, url }) => {
              try {
                const response = await fetch(url);
                if (!response.ok) {
                  failedAssetIds.add(id);
                  return;
                }
                const blob = await response.blob();
                if (blob.size === 0) {
                  failedAssetIds.add(id);
                  return;
                }
                transformer.assets.set(id, blob);
              } catch {
                failedAssetIds.add(id);
              }
            }),
          );
          const surfaceBlock = content.blocks.children.find(
            (block) => block.flavour === "myoxus:surface",
          );
          if (failedAssetIds.size > 0 && surfaceBlock) {
            const removedBlockIds = new Set<string>();
            surfaceBlock.children = surfaceBlock.children.filter((child) => {
              const sourceId = child.props?.sourceId;
              if (
                typeof sourceId === "string" &&
                failedAssetIds.has(sourceId)
              ) {
                removedBlockIds.add(child.id);
                return false;
              }
              return true;
            });
            if (removedBlockIds.size > 0) {
              for (const child of surfaceBlock.children) {
                if (child.flavour === "myoxus:frame") {
                  const childIds = child.props?.childElementIds as
                    Record<string, boolean> | undefined;
                  if (childIds) {
                    for (const removedId of removedBlockIds) {
                      delete childIds[removedId];
                    }
                  }
                }
              }
            }
          }
        }

        await job.insertTemplate(content, ensureDestination);

        for (const entry of host.store.getBlocksByFlavour("myoxus:frame")) {
          if (!beforeFrameIds.has(entry.id)) {
            const frame = entry.model as FrameBlockModel;
            if (frame.props.presentationIndex !== presentationIndex) {
              frame.props.presentationIndex = presentationIndex;
            }
            insertedFrameIds.push(entry.id);
          }
        }

        contents.push(content);
        allImages.push(images);
        getSurfaceElementFromEditor(host)?.refresh();
      }

      if (resolvedTemplate) {
        EdgelessFrameManager.syncSlideNumberElements(host.store);
      }

      host.store.captureSync();

      const firstFrame = insertedFrameIds[0]
        ? (host.store.getBlock(insertedFrameIds[0])?.model as
            FrameBlockModel | undefined)
        : undefined;
      if (firstFrame?.xywh) {
        gfx.viewport.setViewportByBound(
          Bound.deserialize(firstFrame.xywh),
          [40, 40, 40, 40],
          true,
        );
      } else {
        gfx.fitToScreen();
      }

      if (insertedFrameIds.length > 0) {
        gfx.selection.set({
          elements: insertedFrameIds,
          editing: false,
        });
      }

      return { contents, images: allImages, frameIds: insertedFrameIds };
    },
  };
}
