// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import { sanitizeWordUrl } from "./sanitize";
import {
  BODY_STORY_ID,
  clampUtf16Offset,
  createWordDocId,
  deleteInlineEmbedAtOffset,
  ensureWordDocRoot,
  getParagraphYText,
  getWordDocMeta,
  getWordDocObjects,
  getWordDocStories,
  insertInlineObjectInParagraph,
  insertParagraph,
  insertTextInParagraph,
  listOrderedStoryBlocks,
  readMapField,
  toPlainObject,
  type WordDocCharProps,
  type WordDocInlineObject,
  type WordDocTextDeltaOp,
} from "./story-ops";

export const WORD_DOC_MAX_ALT_TEXT = 10_000;
export const WORD_DOC_MIN_DRAWING_PT = 4;
export const WORD_DOC_MAX_DRAWING_PT = 4_000;

export type WordDocWrapMode =
  | "inline"
  | "square"
  | "tight"
  | "through"
  | "topAndBottom"
  | "behindText"
  | "inFrontOfText";

export type WordDocWrapText = "bothSides" | "left" | "right" | "largest";

export type WordDocFloatAnchor =
  | "column"
  | "margin"
  | "page"
  | "paragraph"
  | "leftMargin"
  | "rightMargin"
  | "topMargin"
  | "bottomMargin"
  | "insideMargin"
  | "outsideMargin"
  | "character"
  | "line";

export type WordDocFloatAlign =
  "start" | "center" | "end" | "inside" | "outside";

export interface WordDocAltText {
  text?: string;
  title?: string;
  decorative?: boolean;
}

export interface WordDocFloatPlacement {
  wrap: WordDocWrapMode;
  wrapText?: WordDocWrapText;
  hRel: WordDocFloatAnchor;
  vRel: WordDocFloatAnchor;
  x: number;
  y: number;
  hAlign?: WordDocFloatAlign;
  vAlign?: WordDocFloatAlign;
  dist: number;
  distTop: number;
  distBottom: number;
  effect: [number, number, number, number];
  rot?: number;
  flipH?: boolean;
  flipV?: boolean;
  wrapPolygon?: unknown;
  alt?: WordDocAltText;
  hidden?: boolean;
  outsideCell?: boolean;
  z?: number;
  page?: number;
  bareTurn?: boolean;
}

export type WordDocImageCrop = [number, number, number, number];

export interface WordDocImageObject {
  readonly objId: string;
  readonly blobKey: string | null;
  readonly packageMediaKey: string | null;
  readonly svgBlobKey: string | null;
  readonly packageSvgMediaKey: string | null;
  readonly w: number;
  readonly h: number;
  readonly alt: string;
  readonly float: WordDocFloatPlacement;
  readonly crop: WordDocImageCrop;
  readonly fx?: Record<string, unknown>;
  readonly oleRef: string | null;
}

export interface WordDocGraphicObject {
  readonly objId: string;
  readonly w: number;
  readonly h: number;
  readonly alt: string;
  readonly float: WordDocFloatPlacement;
  readonly graphicKind: string;
  readonly opaqueRef: string | null;
}

export interface WordDocImageLocation {
  readonly storyId: string;
  readonly blockId: string;
  readonly offset: number;
  readonly link: string | null;
  readonly linkTooltip: string | null;
  readonly image: WordDocImageObject;
}

export interface WordDocGraphicLocation {
  readonly storyId: string;
  readonly blockId: string;
  readonly offset: number;
  readonly graphic: WordDocGraphicObject;
}

export interface InsertWordImageOptions {
  readonly blobKey?: string;
  readonly packageMediaKey?: string;
  readonly svgBlobKey?: string;
  readonly widthPt: number;
  readonly heightPt: number;
  readonly alt?: string;
  readonly title?: string;
  readonly decorative?: boolean;
  readonly float?: Partial<WordDocFloatPlacement>;
  readonly crop?: readonly [number, number, number, number];
  readonly link?: string;
  readonly linkTooltip?: string;
  readonly attrs?: WordDocCharProps;
  readonly objId?: string;
  readonly origin?: unknown;
}

export interface UpdateWordImagePatch {
  readonly widthPt?: number;
  readonly heightPt?: number;
  readonly lockAspectRatio?: boolean;
  readonly alt?: string;
  readonly title?: string;
  readonly decorative?: boolean;
  readonly crop?: readonly [number, number, number, number] | null;
  readonly float?: Partial<WordDocFloatPlacement>;
  readonly origin?: unknown;
}

export interface InsertWordCaptionOptions {
  readonly label?: string;
  readonly sequenceName?: string;
  readonly captionText?: string;
  readonly separator?: string;
  readonly style?: string;
  readonly blockId?: string;
  readonly fieldObjId?: string;
  readonly origin?: unknown;
}

const VALID_WRAP_MODES = new Set<WordDocWrapMode>([
  "inline",
  "square",
  "tight",
  "through",
  "topAndBottom",
  "behindText",
  "inFrontOfText",
]);

const VALID_WRAP_TEXT = new Set<WordDocWrapText>([
  "bothSides",
  "left",
  "right",
  "largest",
]);

const VALID_ANCHORS = new Set<WordDocFloatAnchor>([
  "column",
  "margin",
  "page",
  "paragraph",
  "leftMargin",
  "rightMargin",
  "topMargin",
  "bottomMargin",
  "insideMargin",
  "outsideMargin",
  "character",
  "line",
]);

const VALID_ALIGNS = new Set<WordDocFloatAlign>([
  "start",
  "center",
  "end",
  "inside",
  "outside",
]);

export const DEFAULT_WORD_FLOAT_PLACEMENT: Readonly<WordDocFloatPlacement> = {
  wrap: "inline",
  hRel: "column",
  vRel: "column",
  x: 0,
  y: 0,
  dist: 0,
  distTop: 0,
  distBottom: 0,
  effect: [0, 0, 0, 0],
};

function finiteOr(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function clampRotation(deg: number): number {
  if (!Number.isFinite(deg)) return 0;
  const mod = ((deg % 360) + 360) % 360;
  return Object.is(mod, -0) ? 0 : mod;
}

export function clampDrawingDimensionPt(
  value: number,
  fallback: number,
): number {
  if (!Number.isFinite(value) || value <= 0) return fallback;
  return Math.max(
    WORD_DOC_MIN_DRAWING_PT,
    Math.min(WORD_DOC_MAX_DRAWING_PT, value),
  );
}

/**
 * Validate a workspace blob key or package media key stored in `objects[*]` or
 * `meta.svgImages`. Rejects empty strings, control characters, URL schemes,
 * network paths, path traversal, and raw SVG/XML payloads (`word_doc_guard.rs`).
 */
export function sanitizeWordMediaKey(raw: string): string {
  if (typeof raw !== "string") {
    throw new Error("Word media key must be a string");
  }
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > 512) {
    throw new Error("Word media key must be between 1 and 512 characters");
  }
  for (let i = 0; i < trimmed.length; i++) {
    const code = trimmed.charCodeAt(i);
    if (
      code <= 0x1f ||
      code === 0x7f ||
      (code >= 0x80 && code <= 0x9f) ||
      code === 0xfffe ||
      code === 0xffff
    ) {
      throw new Error("Word media key contains control characters");
    }
  }
  const compact = trimmed.replace(/\s+/g, "");
  if (
    trimmed.includes("<") ||
    trimmed.includes(">") ||
    trimmed.includes("..") ||
    compact.replace(/\\/g, "/").startsWith("//")
  ) {
    throw new Error(`Unsafe Word media key rejected: ${raw}`);
  }
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(compact) || trimmed.startsWith("#")) {
    throw new Error(`URL scheme not permitted in Word media key: ${raw}`);
  }
  return trimmed;
}

export function capWordAltText(raw: string): string {
  if (typeof raw !== "string") return "";
  return Array.from(raw).slice(0, WORD_DOC_MAX_ALT_TEXT).join("");
}

export function normalizeImageCrop(raw: unknown): WordDocImageCrop {
  if (!Array.isArray(raw) || raw.length !== 4) {
    return [0, 0, 0, 0];
  }
  let left = Math.max(0, Math.min(0.95, finiteOr(raw[0], 0)));
  let top = Math.max(0, Math.min(0.95, finiteOr(raw[1], 0)));
  let right = Math.max(0, Math.min(0.95, finiteOr(raw[2], 0)));
  let bottom = Math.max(0, Math.min(0.95, finiteOr(raw[3], 0)));
  if (left + right > 0.95) {
    const scale = 0.95 / (left + right);
    left *= scale;
    right *= scale;
  }
  if (top + bottom > 0.95) {
    const scale = 0.95 / (top + bottom);
    top *= scale;
    bottom *= scale;
  }
  return [left, top, right, bottom];
}

function isZeroCrop(crop: WordDocImageCrop): boolean {
  return crop[0] === 0 && crop[1] === 0 && crop[2] === 0 && crop[3] === 0;
}

export function normalizeFloatPlacement(raw: unknown): WordDocFloatPlacement {
  const obj = toPlainObject(raw);
  if (!obj) return structuredClone(DEFAULT_WORD_FLOAT_PLACEMENT);

  const wrap = VALID_WRAP_MODES.has(obj.wrap as WordDocWrapMode)
    ? (obj.wrap as WordDocWrapMode)
    : "inline";
  const hRel = VALID_ANCHORS.has(obj.hRel as WordDocFloatAnchor)
    ? (obj.hRel as WordDocFloatAnchor)
    : "column";
  const vRel = VALID_ANCHORS.has(obj.vRel as WordDocFloatAnchor)
    ? (obj.vRel as WordDocFloatAnchor)
    : "column";

  const effectRaw = Array.isArray(obj.effect) ? obj.effect : [0, 0, 0, 0];
  const effect: [number, number, number, number] = [
    Math.max(0, Math.min(1584, finiteOr(effectRaw[0], 0))),
    Math.max(0, Math.min(1584, finiteOr(effectRaw[1], 0))),
    Math.max(0, Math.min(1584, finiteOr(effectRaw[2], 0))),
    Math.max(0, Math.min(1584, finiteOr(effectRaw[3], 0))),
  ];

  const out: WordDocFloatPlacement = {
    wrap,
    hRel,
    vRel,
    x: finiteOr(obj.x, 0),
    y: finiteOr(obj.y, 0),
    dist: Math.max(0, finiteOr(obj.dist, 0)),
    distTop: Math.max(0, finiteOr(obj.distTop, 0)),
    distBottom: Math.max(0, finiteOr(obj.distBottom, 0)),
    effect,
  };

  if (
    VALID_WRAP_TEXT.has(obj.wrapText as WordDocWrapText) &&
    obj.wrapText !== "bothSides"
  ) {
    out.wrapText = obj.wrapText as WordDocWrapText;
  }
  if (VALID_ALIGNS.has(obj.hAlign as WordDocFloatAlign)) {
    out.hAlign = obj.hAlign as WordDocFloatAlign;
  }
  if (VALID_ALIGNS.has(obj.vAlign as WordDocFloatAlign)) {
    out.vAlign = obj.vAlign as WordDocFloatAlign;
  }
  if (typeof obj.rot === "number" && Number.isFinite(obj.rot)) {
    const rot = clampRotation(obj.rot);
    if (rot !== 0) out.rot = rot;
  }
  if (obj.flipH === true) out.flipH = true;
  if (obj.flipV === true) out.flipV = true;
  if (obj.wrapPolygon && typeof obj.wrapPolygon === "object") {
    out.wrapPolygon = structuredClone(obj.wrapPolygon);
  }
  const altRaw = toPlainObject(obj.alt);
  if (altRaw) {
    const alt: WordDocAltText = {};
    if (typeof altRaw.text === "string" && altRaw.text.length > 0) {
      alt.text = capWordAltText(altRaw.text);
    }
    if (typeof altRaw.title === "string" && altRaw.title.length > 0) {
      alt.title = capWordAltText(altRaw.title);
    }
    if (altRaw.decorative === true) {
      alt.decorative = true;
    }
    if (alt.text || alt.title || alt.decorative) {
      out.alt = alt;
    }
  }
  if (obj.hidden === true) out.hidden = true;
  if (obj.outsideCell === true) out.outsideCell = true;
  if (typeof obj.z === "number" && Number.isFinite(obj.z) && obj.z > 0) {
    out.z = Math.min(0xffff_ffff, Math.floor(obj.z));
  }
  if (
    typeof obj.page === "number" &&
    Number.isFinite(obj.page) &&
    obj.page > 0
  ) {
    out.page = Math.min(0xffff_ffff, Math.floor(obj.page));
  }
  if (obj.bareTurn === true) out.bareTurn = true;

  return out;
}

export function isDefaultFloatPlacement(float: WordDocFloatPlacement): boolean {
  return (
    float.wrap === "inline" &&
    (!float.wrapText || float.wrapText === "bothSides") &&
    float.hRel === "column" &&
    float.vRel === "column" &&
    float.x === 0 &&
    float.y === 0 &&
    float.hAlign === undefined &&
    float.vAlign === undefined &&
    float.dist === 0 &&
    float.distTop === 0 &&
    float.distBottom === 0 &&
    float.effect.every((v) => v === 0) &&
    !float.rot &&
    !float.flipH &&
    !float.flipV &&
    float.wrapPolygon === undefined &&
    !float.alt &&
    !float.hidden &&
    !float.outsideCell &&
    !float.z &&
    !float.page &&
    !float.bareTurn
  );
}

function readSvgPointerMap(
  ydoc: Y.Doc,
  metaKey: "svgImages" | "packageSvgImages",
): Map<string, string> {
  const out = new Map<string, string>();
  const meta = getWordDocMeta(ydoc);
  const raw = meta?.get(metaKey);
  if (raw instanceof Y.Map) {
    raw.forEach((value, key) => {
      if (typeof value === "string" && value.trim().length > 0) {
        out.set(key, value);
      } else if (value instanceof Y.Map) {
        const bk = value.get("blobKey");
        if (typeof bk === "string" && bk.trim().length > 0) {
          out.set(key, bk);
        }
      } else if (typeof value === "object" && value !== null) {
        const bk = (value as Record<string, unknown>).blobKey;
        if (typeof bk === "string" && bk.trim().length > 0) {
          out.set(key, bk);
        }
      }
    });
  } else if (typeof raw === "object" && raw !== null) {
    for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
      if (typeof value === "string" && value.trim().length > 0) {
        out.set(key, value);
      } else if (typeof value === "object" && value !== null) {
        const bk = (value as Record<string, unknown>).blobKey;
        if (typeof bk === "string" && bk.trim().length > 0) {
          out.set(key, bk);
        }
      }
    }
  }
  return out;
}

function ensureSvgImagesMap(ydoc: Y.Doc): Y.Map<unknown> {
  const meta = getWordDocMeta(ydoc);
  if (!meta) {
    throw new Error("Missing myoxus:word-doc.meta");
  }
  const existing = meta.get("svgImages");
  if (existing instanceof Y.Map) {
    return existing;
  }
  const created = new Y.Map<unknown>();
  if (typeof existing === "object" && existing !== null) {
    for (const [k, v] of Object.entries(existing as Record<string, unknown>)) {
      if (typeof v === "string" && v.trim().length > 0) {
        created.set(k, v);
      } else if (typeof v === "object" && v !== null) {
        const bk = (v as Record<string, unknown>).blobKey;
        if (typeof bk === "string" && bk.trim().length > 0) {
          created.set(k, bk);
        }
      }
    }
  }
  meta.set("svgImages", created);
  return created;
}

/**
 * Associate or clear a sanitized SVG workspace blob pointer in `meta.svgImages`
 * for a raster image fallback key (never storing raw SVG XML in Yjs).
 */
export function setWordImageSvgPointer(
  ydoc: Y.Doc,
  rasterKey: string,
  svgBlobKey: string | null,
  origin?: unknown,
): void {
  ensureWordDocRoot(ydoc, origin);
  const safeRaster = sanitizeWordMediaKey(rasterKey);
  const safeSvg = svgBlobKey === null ? null : sanitizeWordMediaKey(svgBlobKey);

  ydoc.transact(() => {
    const svgMap = ensureSvgImagesMap(ydoc);
    if (safeSvg === null) {
      svgMap.delete(safeRaster);
    } else {
      svgMap.set(safeRaster, safeSvg);
    }
  }, origin);
}

/**
 * Insert an inline or floating image into `objects[objId]` and embed `{ objId }`
 * at `utf16Offset`. Enforces workspace blob/media key sanitization, SVG blob
 * pointer storage in `meta.svgImages`, and `sanitizeWordUrl` for drawing links.
 */
export function insertWordImage(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  options: InsertWordImageOptions,
): { objId: string; offset: number } {
  ensureWordDocRoot(ydoc, options.origin);
  if (!options.blobKey && !options.packageMediaKey) {
    throw new Error("Word image requires either blobKey or packageMediaKey");
  }

  const blobKey = options.blobKey
    ? sanitizeWordMediaKey(options.blobKey)
    : undefined;
  const packageMediaKey = options.packageMediaKey
    ? sanitizeWordMediaKey(options.packageMediaKey)
    : undefined;
  const svgBlobKey = options.svgBlobKey
    ? sanitizeWordMediaKey(options.svgBlobKey)
    : undefined;

  const w = clampDrawingDimensionPt(options.widthPt, 144);
  const h = clampDrawingDimensionPt(options.heightPt, 108);
  const alt = options.alt ? capWordAltText(options.alt) : "";
  const crop = options.crop
    ? normalizeImageCrop(options.crop)
    : ([0, 0, 0, 0] as WordDocImageCrop);

  const floatBase: Record<string, unknown> = {
    ...DEFAULT_WORD_FLOAT_PLACEMENT,
    ...options.float,
  };
  if (options.title !== undefined || options.decorative !== undefined) {
    const existingAlt = toPlainObject(floatBase.alt) ?? {};
    if (options.title !== undefined) existingAlt.title = options.title;
    if (options.decorative !== undefined) {
      existingAlt.decorative = options.decorative;
    }
    floatBase.alt = existingAlt;
  }
  const float = normalizeFloatPlacement(floatBase);

  const embedAttrs: WordDocCharProps = { ...options.attrs };
  const rawLink =
    options.link !== undefined
      ? options.link
      : typeof embedAttrs.link === "string"
        ? embedAttrs.link
        : undefined;
  if (rawLink !== undefined && rawLink.trim().length > 0) {
    const sanitized = sanitizeWordUrl(rawLink);
    if (!sanitized.ok) {
      throw new Error(`Disallowed image link URL: ${sanitized.reason}`);
    }
    embedAttrs.link = sanitized.href;
    if (options.linkTooltip && options.linkTooltip.trim().length > 0) {
      embedAttrs.linkTooltip = options.linkTooltip.trim();
    }
  } else {
    delete embedAttrs.link;
  }

  const payload: WordDocInlineObject = {
    type: "image",
    w,
    h,
    ...(blobKey ? { blobKey } : {}),
    ...(packageMediaKey ? { packageMediaKey } : {}),
    ...(alt ? { alt } : {}),
    ...(!isDefaultFloatPlacement(float) ? { float } : {}),
    ...(!isZeroCrop(crop) ? { crop } : {}),
  };

  let objId = options.objId ?? createWordDocId();
  let insertedAt = 0;

  ydoc.transact(() => {
    const ytext = getParagraphYText(ydoc, storyId, blockId);
    if (!ytext) {
      throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
    }
    insertedAt = clampUtf16Offset(ytext, utf16Offset);
    objId = insertInlineObjectInParagraph(
      ydoc,
      storyId,
      blockId,
      insertedAt,
      payload,
      {
        objId,
        attrs: Object.keys(embedAttrs).length > 0 ? embedAttrs : undefined,
        origin: options.origin,
      },
    );
    if (svgBlobKey) {
      const rasterKey = packageMediaKey ?? blobKey!;
      const svgMap = ensureSvgImagesMap(ydoc);
      svgMap.set(rasterKey, svgBlobKey);
    }
  }, options.origin);

  return { objId, offset: insertedAt };
}

export function getWordImage(
  ydoc: Y.Doc,
  objId: string,
): WordDocImageObject | null {
  const objects = getWordDocObjects(ydoc);
  const raw = objects?.get(objId);
  if (!(raw instanceof Y.Map) || raw.get("type") !== "image") {
    return null;
  }
  const blobKey =
    typeof raw.get("blobKey") === "string"
      ? (raw.get("blobKey") as string)
      : null;
  const packageMediaKey =
    typeof raw.get("packageMediaKey") === "string"
      ? (raw.get("packageMediaKey") as string)
      : null;
  const svgMap = readSvgPointerMap(ydoc, "svgImages");
  const pkgSvgMap = readSvgPointerMap(ydoc, "packageSvgImages");
  const svgBlobKey =
    (packageMediaKey ? svgMap.get(packageMediaKey) : undefined) ??
    (blobKey ? svgMap.get(blobKey) : undefined) ??
    null;
  const packageSvgMediaKey =
    (packageMediaKey ? pkgSvgMap.get(packageMediaKey) : undefined) ??
    (blobKey ? pkgSvgMap.get(blobKey) : undefined) ??
    null;

  return {
    objId,
    blobKey,
    packageMediaKey,
    svgBlobKey,
    packageSvgMediaKey,
    w: clampDrawingDimensionPt(finiteOr(raw.get("w"), 72), 72),
    h: clampDrawingDimensionPt(finiteOr(raw.get("h"), 72), 72),
    alt: typeof raw.get("alt") === "string" ? (raw.get("alt") as string) : "",
    float: normalizeFloatPlacement(raw.get("float")),
    crop: normalizeImageCrop(raw.get("crop")),
    fx: toPlainObject(raw.get("fx")),
    oleRef:
      typeof raw.get("oleRef") === "string"
        ? (raw.get("oleRef") as string)
        : null,
  };
}

/**
 * Read a preserved `Graphic` object (Chart, SmartArt, InkML) without mutating
 * its `opaqueRef` package binding.
 */
export function getWordGraphic(
  ydoc: Y.Doc,
  objId: string,
): WordDocGraphicObject | null {
  const objects = getWordDocObjects(ydoc);
  const raw = objects?.get(objId);
  if (!(raw instanceof Y.Map) || raw.get("type") !== "graphic") {
    return null;
  }
  return {
    objId,
    w: clampDrawingDimensionPt(finiteOr(raw.get("w"), 120), 120),
    h: clampDrawingDimensionPt(finiteOr(raw.get("h"), 90), 90),
    alt: typeof raw.get("alt") === "string" ? (raw.get("alt") as string) : "",
    float: normalizeFloatPlacement(raw.get("float")),
    graphicKind:
      typeof raw.get("graphicKind") === "string"
        ? (raw.get("graphicKind") as string)
        : "chart",
    opaqueRef:
      typeof raw.get("opaqueRef") === "string"
        ? (raw.get("opaqueRef") as string)
        : null,
  };
}

/**
 * Update display geometry, aspect-locked resize, crop, alt text, or floating
 * wrap placement on an existing image object while preserving `blobKey`,
 * `packageMediaKey`, `fx`, and `oleRef`.
 */
export function updateWordImage(
  ydoc: Y.Doc,
  objId: string,
  patch: UpdateWordImagePatch,
): WordDocImageObject | null {
  const objects = getWordDocObjects(ydoc);
  const objMap = objects?.get(objId);
  if (!(objMap instanceof Y.Map) || objMap.get("type") !== "image") {
    return null;
  }

  const currentW = clampDrawingDimensionPt(finiteOr(objMap.get("w"), 72), 72);
  const currentH = clampDrawingDimensionPt(finiteOr(objMap.get("h"), 72), 72);
  const aspect = currentH > 0 ? currentW / currentH : 1;

  let nextW = currentW;
  let nextH = currentH;
  if (patch.widthPt !== undefined && patch.heightPt !== undefined) {
    nextW = clampDrawingDimensionPt(patch.widthPt, currentW);
    nextH = clampDrawingDimensionPt(patch.heightPt, currentH);
  } else if (patch.widthPt !== undefined) {
    nextW = clampDrawingDimensionPt(patch.widthPt, currentW);
    if (patch.lockAspectRatio !== false && aspect > 0) {
      nextH = clampDrawingDimensionPt(nextW / aspect, currentH);
    }
  } else if (patch.heightPt !== undefined) {
    nextH = clampDrawingDimensionPt(patch.heightPt, currentH);
    if (patch.lockAspectRatio !== false && aspect > 0) {
      nextW = clampDrawingDimensionPt(nextH * aspect, currentW);
    }
  }

  const currentFloat = normalizeFloatPlacement(objMap.get("float"));
  const mergedFloatRaw: Record<string, unknown> = {
    ...currentFloat,
    ...patch.float,
  };
  const shouldSyncFloatAlt =
    patch.title !== undefined ||
    patch.decorative !== undefined ||
    (patch.alt !== undefined && currentFloat.alt?.text !== undefined);
  if (shouldSyncFloatAlt) {
    const altObj: WordDocAltText = {
      ...(toPlainObject(mergedFloatRaw.alt) as WordDocAltText | undefined),
    };
    if (patch.alt !== undefined) {
      const capped = capWordAltText(patch.alt);
      altObj.text = capped.length > 0 ? capped : undefined;
    }
    if (patch.title !== undefined) {
      altObj.title = patch.title ? capWordAltText(patch.title) : undefined;
    }
    if (patch.decorative !== undefined) {
      altObj.decorative = patch.decorative ? true : undefined;
    }
    mergedFloatRaw.alt = altObj;
  }
  const nextFloat = normalizeFloatPlacement(mergedFloatRaw);
  const hasSizePatch =
    patch.widthPt !== undefined || patch.heightPt !== undefined;

  ydoc.transact(() => {
    if (hasSizePatch) {
      objMap.set("w", nextW);
      objMap.set("h", nextH);
    }

    if (patch.alt !== undefined) {
      const capped = capWordAltText(patch.alt);
      if (capped.length > 0) {
        objMap.set("alt", capped);
      } else {
        objMap.delete("alt");
      }
    }

    if (patch.crop !== undefined) {
      if (patch.crop === null) {
        objMap.delete("crop");
      } else {
        const crop = normalizeImageCrop(patch.crop);
        if (isZeroCrop(crop)) {
          objMap.delete("crop");
        } else {
          objMap.set("crop", crop);
        }
      }
    }

    if (patch.float !== undefined || shouldSyncFloatAlt) {
      if (isDefaultFloatPlacement(nextFloat)) {
        objMap.delete("float");
      } else {
        objMap.set("float", nextFloat);
      }
    }
  }, patch.origin);

  return getWordImage(ydoc, objId);
}

function findObjectEmbedOffset(
  ytext: Y.Text,
  objId: string,
): { offset: number; attributes?: Readonly<WordDocCharProps> } | null {
  let cursor = 0;
  for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
    if (typeof op.insert === "string") {
      cursor += op.insert.length;
    } else if (
      op.insert &&
      typeof op.insert === "object" &&
      "objId" in op.insert &&
      op.insert.objId === objId
    ) {
      return { offset: cursor, attributes: op.attributes };
    } else {
      cursor += 1;
    }
  }
  return null;
}

/**
 * Set or clear a sanitized hyperlink (`http:`, `https:`, `mailto:`, `#bookmark`)
 * on an embedded drawing (`image`, `shape`, or `graphic`) inside `para.text`.
 */
export function setWordDrawingLink(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  objId: string,
  rawUrl: string | null,
  tooltip?: string,
  origin?: unknown,
): boolean {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return false;

  const found = findObjectEmbedOffset(ytext, objId);
  if (!found) return false;

  if (rawUrl === null || rawUrl.trim().length === 0) {
    ydoc.transact(() => {
      ytext.format(found.offset, 1, { link: null, linkTooltip: null });
    }, origin);
    return true;
  }

  const checked = sanitizeWordUrl(rawUrl);
  if (!checked.ok) {
    throw new Error(`Disallowed drawing link URL: ${checked.reason}`);
  }

  ydoc.transact(() => {
    const attrs: Record<string, unknown> = {
      link: checked.href,
      linkTooltip: tooltip && tooltip.trim().length > 0 ? tooltip.trim() : null,
    };
    ytext.format(found.offset, 1, attrs);
  }, origin);
  return true;
}

function collectMediaKeysFromInlineObj(
  raw: unknown,
  activeKeys: Set<string>,
  depth = 0,
): void {
  if (depth > 32) return;
  const obj = toPlainObject(raw);
  if (!obj) return;
  if (obj.type === "image") {
    if (typeof obj.blobKey === "string") activeKeys.add(obj.blobKey);
    if (typeof obj.packageMediaKey === "string") {
      activeKeys.add(obj.packageMediaKey);
    }
    return;
  }
  if (obj.type === "group") {
    const rawChildren =
      raw instanceof Y.Map ? raw.get("children") : obj.children;
    const children =
      rawChildren instanceof Y.Array
        ? rawChildren.toArray()
        : Array.isArray(rawChildren)
          ? rawChildren
          : [];
    for (const child of children) {
      const childObj = toPlainObject(child);
      if (childObj?.obj !== undefined) {
        collectMediaKeysFromInlineObj(childObj.obj, activeKeys, depth + 1);
      }
    }
  }
}

/**
 * Remove `meta.svgImages` pointers that are no longer referenced by any live
 * image (top-level or nested inside a `group`), `meta.settings.pagePicture`, or
 * table cell `props.picture`.
 */
export function pruneUnreferencedSvgPointers(
  ydoc: Y.Doc,
  candidateKeys?: readonly string[],
): void {
  if (candidateKeys !== undefined && candidateKeys.length === 0) return;
  const objects = getWordDocObjects(ydoc);
  const meta = getWordDocMeta(ydoc);
  const svgMap = meta?.get("svgImages");
  if (!(svgMap instanceof Y.Map)) return;

  const activeKeys = new Set<string>();
  objects?.forEach((rawObj) => {
    collectMediaKeysFromInlineObj(rawObj, activeKeys, 0);
  });

  // Preserve page background picture media key (`meta.settings.pagePicture.media`).
  const settings = toPlainObject(meta?.get("settings"));
  const pagePic = toPlainObject(settings?.pagePicture);
  if (typeof pagePic?.media === "string" && pagePic.media.length > 0) {
    activeKeys.add(pagePic.media);
  }

  // Preserve table cell background picture media keys (`cells[*].props.picture.media`).
  const stories = getWordDocStories(ydoc);
  stories?.forEach((rawStory) => {
    if (!(rawStory instanceof Y.Map)) return;
    const blocks = rawStory.get("blocks");
    if (!(blocks instanceof Y.Map)) return;
    blocks.forEach((rawBlock) => {
      if (!(rawBlock instanceof Y.Map) || rawBlock.get("kind") !== "table") {
        return;
      }
      const cells = rawBlock.get("cells");
      if (!(cells instanceof Y.Map)) return;
      cells.forEach((rawCell) => {
        const cellObj = toPlainObject(rawCell);
        const props = toPlainObject(cellObj?.props);
        const pic = toPlainObject(props?.picture);
        if (typeof pic?.media === "string" && pic.media.length > 0) {
          activeKeys.add(pic.media);
        }
      });
    });
  });

  const keysToCheck: string[] = [];
  if (candidateKeys !== undefined) {
    keysToCheck.push(...candidateKeys);
  } else {
    svgMap.forEach((_v, k) => keysToCheck.push(k));
  }
  for (const key of keysToCheck) {
    if (!activeKeys.has(key)) {
      svgMap.delete(key);
    }
  }
}

/**
 * Remove an image embed from its paragraph, prune the `objects[objId]` entry,
 * and clean up any orphaned `meta.svgImages` pointer.
 */
export function deleteWordImage(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  objId: string,
  origin?: unknown,
): boolean {
  const img = getWordImage(ydoc, objId);
  if (!img) return false;

  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return false;
  const found = findObjectEmbedOffset(ytext, objId);
  if (!found) return false;

  const candidateKeys: string[] = [];
  if (img.blobKey) candidateKeys.push(img.blobKey);
  if (img.packageMediaKey) candidateKeys.push(img.packageMediaKey);

  let removed = false;
  ydoc.transact(() => {
    removed = deleteInlineEmbedAtOffset(
      ydoc,
      storyId,
      blockId,
      found.offset,
      origin,
    );
    if (removed) {
      pruneUnreferencedSvgPointers(ydoc, candidateKeys);
    }
  }, origin);

  return removed;
}

function collectStoryIdsForScan(ydoc: Y.Doc, storyId?: string): string[] {
  if (storyId !== undefined) return [storyId];
  const stories = getWordDocStories(ydoc);
  if (!stories) return [];
  const ids: string[] = [];
  stories.forEach((_v, k) => ids.push(k));
  ids.sort((a, b) => {
    if (a === BODY_STORY_ID) return -1;
    if (b === BODY_STORY_ID) return 1;
    return a < b ? -1 : a > b ? 1 : 0;
  });
  return ids;
}

export function listWordImages(
  ydoc: Y.Doc,
  storyId?: string,
): WordDocImageLocation[] {
  const out: WordDocImageLocation[] = [];
  for (const sid of collectStoryIdsForScan(ydoc, storyId)) {
    for (const block of listOrderedStoryBlocks(ydoc, sid)) {
      if (block.kind !== "para") continue;
      let offset = 0;
      for (const op of block.text.toDelta() as WordDocTextDeltaOp[]) {
        if (typeof op.insert === "string") {
          offset += op.insert.length;
        } else if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          const image = getWordImage(ydoc, op.insert.objId);
          if (image) {
            out.push({
              storyId: sid,
              blockId: block.blockId,
              offset,
              link:
                typeof op.attributes?.link === "string"
                  ? op.attributes.link
                  : null,
              linkTooltip:
                typeof op.attributes?.linkTooltip === "string"
                  ? op.attributes.linkTooltip
                  : null,
              image,
            });
          }
          offset += 1;
        } else {
          offset += 1;
        }
      }
    }
  }
  return out;
}

export function listPreservedGraphics(
  ydoc: Y.Doc,
  storyId?: string,
): WordDocGraphicLocation[] {
  const out: WordDocGraphicLocation[] = [];
  for (const sid of collectStoryIdsForScan(ydoc, storyId)) {
    for (const block of listOrderedStoryBlocks(ydoc, sid)) {
      if (block.kind !== "para") continue;
      let offset = 0;
      for (const op of block.text.toDelta() as WordDocTextDeltaOp[]) {
        if (typeof op.insert === "string") {
          offset += op.insert.length;
        } else if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          const graphic = getWordGraphic(ydoc, op.insert.objId);
          if (graphic) {
            out.push({
              storyId: sid,
              blockId: block.blockId,
              offset,
              graphic,
            });
          }
          offset += 1;
        } else {
          offset += 1;
        }
      }
    }
  }
  return out;
}

function countSeqFieldsUpToBlock(
  ydoc: Y.Doc,
  storyId: string,
  stopAfterBlockId: string,
  seqName: string,
): number {
  const objects = getWordDocObjects(ydoc);
  const pattern = new RegExp(
    `^SEQ\\s+${seqName.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(?:\\s|$)`,
    "i",
  );
  let count = 0;
  for (const block of listOrderedStoryBlocks(ydoc, storyId)) {
    if (block.kind === "para") {
      for (const op of block.text.toDelta() as WordDocTextDeltaOp[]) {
        if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          const obj = objects?.get(op.insert.objId);
          const type = readMapField(
            obj as Y.Map<unknown> | Record<string, unknown> | undefined,
            "type",
          );
          const instr = readMapField(
            obj as Y.Map<unknown> | Record<string, unknown> | undefined,
            "instr",
          );
          if (
            (type === "field" || type === "fieldStart") &&
            typeof instr === "string" &&
            pattern.test(instr.trim())
          ) {
            count += 1;
          }
        }
      }
    }
    if (block.blockId === stopAfterBlockId) break;
  }
  return count;
}

/**
 * Insert a standard Word caption paragraph (`style: "Caption"`) containing a
 * live `SEQ <sequenceName> \* ARABIC` field (`SEQ Figure` or `SEQ Table`) after
 * `afterBlockId`.
 */
export function insertWordCaption(
  ydoc: Y.Doc,
  storyId: string,
  afterBlockId: string,
  options: InsertWordCaptionOptions = {},
): { blockId: string; fieldObjId: string; number: number } {
  ensureWordDocRoot(ydoc, options.origin);
  const seqName = (options.sequenceName ?? options.label ?? "Figure")
    .trim()
    .replace(/[^A-Za-z0-9_]/g, "");
  if (!seqName) {
    throw new Error("Caption sequence identifier must be alphanumeric");
  }
  const label = (options.label ?? seqName).trim() || seqName;
  const separator = options.separator ?? ": ";
  const captionText = options.captionText ?? "";
  const style = options.style ?? "Caption";

  let blockId = options.blockId ?? createWordDocId();
  let fieldObjId = options.fieldObjId ?? createWordDocId();
  let number = 1;

  ydoc.transact(() => {
    number = countSeqFieldsUpToBlock(ydoc, storyId, afterBlockId, seqName) + 1;
    const inserted = insertParagraph(ydoc, storyId, {
      afterBlockId,
      blockId,
      props: { style },
      origin: options.origin,
    });
    blockId = inserted.blockId;

    const prefix = `${label} `;
    let pos = insertTextInParagraph(
      ydoc,
      storyId,
      blockId,
      0,
      prefix,
      undefined,
      options.origin,
    );
    fieldObjId = insertInlineObjectInParagraph(
      ydoc,
      storyId,
      blockId,
      pos,
      {
        type: "field",
        instr: `SEQ ${seqName} \\* ARABIC`,
        result: String(number),
        dirty: true,
      },
      { objId: fieldObjId, origin: options.origin },
    );
    pos += 1;
    if (captionText.length > 0) {
      insertTextInParagraph(
        ydoc,
        storyId,
        blockId,
        pos,
        `${separator}${captionText}`,
        undefined,
        options.origin,
      );
    }
  }, options.origin);

  return { blockId, fieldObjId, number };
}
