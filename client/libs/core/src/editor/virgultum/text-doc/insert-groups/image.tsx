// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  WorkspaceService,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { ImageIcon } from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import { Button, notify, ToolbarRibbonGroup } from "@myoxus/ui-facade";
import {
  BODY_STORY_ID,
  CELL_STORY_PREFIX,
  createParagraphRelPos,
  isCollapsedWordSelection,
  listOrderedStoryBlocks,
  resolveParagraphRelPos,
  type TextDocParaBlock,
  type TextDocSelection,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import {
  clampDrawingDimensionPt,
  insertWordImage,
} from "@virgultum/content/text-doc/image-ops";
import { listDocumentSections } from "@virgultum/content/text-doc/section-ops";
import {
  type ChangeEvent,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

import { locateActiveWordTable } from "../node-renderers/table-view";
import { deleteTextSelectionInSession } from "../selection-ops";
import type { TextDocInsertGroupProps } from "./index";

const MAX_RASTER_IMAGE_BYTES = 32 * 1024 * 1024;
const MAX_SVG_IMAGE_BYTES = 8 * 1024 * 1024;
const PX_TO_PT = 72 / 96;
const MAX_SVG_RASTER_DIM = 1600;
const SVG_SNIFF_PREFIX_BYTES = 4096;
const ACCEPTED_IMAGE_ATTR =
  "image/png,image/jpeg,image/gif,image/webp,image/bmp,image/svg+xml";

const FORBIDDEN_SVG_ELEMENTS = new Set([
  "script",
  "foreignobject",
  "iframe",
  "object",
  "embed",
  "applet",
  "audio",
  "video",
  "handler",
  "listener",
  "animate",
  "animatemotion",
  "animatetransform",
  "set",
]);

export type SniffedImageFormat =
  | { readonly kind: "raster"; readonly mime: string }
  | { readonly kind: "svg"; readonly mime: "image/svg+xml" };

export interface ValidatedSvgPayload {
  readonly svgBytes: Uint8Array;
  readonly rasterSvgBlob: Blob;
  readonly naturalW: number;
  readonly naturalH: number;
}

/**
 * Sniff image magic bytes (matching server `text_doc/media.rs`) so disguised
 * HTML or active payloads fail closed before touching blob storage or `<img>`.
 */
export function sniffSafeImageBytes(
  bytes: Uint8Array,
): SniffedImageFormat | null {
  if (bytes.length === 0 || bytes.length > MAX_RASTER_IMAGE_BYTES) return null;
  if (
    bytes.length >= 8 &&
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47 &&
    bytes[4] === 0x0d &&
    bytes[5] === 0x0a &&
    bytes[6] === 0x1a &&
    bytes[7] === 0x0a
  ) {
    return { kind: "raster", mime: "image/png" };
  }
  if (
    bytes.length >= 3 &&
    bytes[0] === 0xff &&
    bytes[1] === 0xd8 &&
    bytes[2] === 0xff
  ) {
    return { kind: "raster", mime: "image/jpeg" };
  }
  if (
    bytes.length >= 6 &&
    bytes[0] === 0x47 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x38 &&
    (bytes[4] === 0x37 || bytes[4] === 0x39) &&
    bytes[5] === 0x61
  ) {
    return { kind: "raster", mime: "image/gif" };
  }
  if (
    bytes.length >= 12 &&
    bytes[0] === 0x52 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x46 &&
    bytes[8] === 0x57 &&
    bytes[9] === 0x45 &&
    bytes[10] === 0x42 &&
    bytes[11] === 0x50
  ) {
    return { kind: "raster", mime: "image/webp" };
  }
  if (bytes.length >= 14 && bytes[0] === 0x42 && bytes[1] === 0x4d) {
    return { kind: "raster", mime: "image/bmp" };
  }

  if (bytes.length > MAX_SVG_IMAGE_BYTES) return null;

  try {
    const decoder = new TextDecoder("utf-8", { fatal: false });
    const head = decoder
      .decode(bytes.subarray(0, Math.min(bytes.length, SVG_SNIFF_PREFIX_BYTES)))
      .replace(/^\uFEFF/, "")
      .trimStart()
      .toLowerCase();
    if (
      head.startsWith("<!doctype html") ||
      head.includes("<html") ||
      head.includes("<head") ||
      head.includes("<body")
    ) {
      return null;
    }
    if (
      head.includes("<svg") &&
      (head.startsWith("<svg") ||
        head.startsWith("<?xml") ||
        head.startsWith("<!--") ||
        head.startsWith("<!doctype svg"))
    ) {
      return { kind: "svg", mime: "image/svg+xml" };
    }
  } catch {
    return null;
  }
  return null;
}

function parseSvgNumericLength(raw: string | null): number | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.endsWith("%")) return null;
  const match = /^([0-9]+(?:\.[0-9]+)?)(px|pt|pc|mm|cm|in)?$/i.exec(trimmed);
  if (!match) return null;
  const val = Number.parseFloat(match[1]!);
  if (!Number.isFinite(val) || val <= 0) return null;
  const unit = (match[2] ?? "px").toLowerCase();
  switch (unit) {
    case "pt":
      return val * (96 / 72);
    case "pc":
      return val * 16;
    case "in":
      return val * 96;
    case "cm":
      return val * (96 / 2.54);
    case "mm":
      return val * (96 / 25.4);
    default:
      return val;
  }
}

function isSafeSvgHref(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.startsWith("#")) return true;
  const lower = trimmed.replace(/\s+/g, "").toLowerCase();
  // Allow only embedded raster data URIs (never scripts, HTML, SVG recursion,
  // or external network fetches).
  if (
    lower.startsWith("data:image/png;") ||
    lower.startsWith("data:image/jpeg;") ||
    lower.startsWith("data:image/gif;") ||
    lower.startsWith("data:image/webp;")
  ) {
    return true;
  }
  return false;
}

function hasUnsafeCssStyle(styleText: string): boolean {
  const lower = styleText.toLowerCase();
  if (
    lower.includes("javascript:") ||
    lower.includes("expression(") ||
    lower.includes("@import") ||
    styleText.includes("\\")
  ) {
    return true;
  }
  // Reject any url(...) token whose unquoted target does not start with `#`.
  const urlPattern = /url\s*\(([^)]*)\)/gi;
  let match: RegExpExecArray | null;
  while ((match = urlPattern.exec(styleText)) !== null) {
    let target = (match[1] ?? "").trim();
    if (
      (target.startsWith('"') && target.endsWith('"') && target.length >= 2) ||
      (target.startsWith("'") && target.endsWith("'") && target.length >= 2)
    ) {
      target = target.slice(1, -1).trim();
    }
    if (!target.startsWith("#")) {
      return true;
    }
  }
  return false;
}

const MAX_SVG_ELEMENTS = 100_000;
const MAX_SVG_USE_ELEMENTS = 512;

/**
 * Validate SVG bytes strictly using a detached XML `DOMParser` (never touching
 * the live DOM): rejects parser errors, non-`<svg>` roots, processing
 * instructions, active/script/foreignObject elements, `on*` event handlers,
 * external or unsafe href/style/presentation `url(...)` references, and
 * oversized element graphs, while extracting concrete intrinsic dimensions
 * (including `viewBox`-only SVGs) for reliable cross-browser PNG rasterization.
 */
export function validateSafeSvgBytes(
  bytes: Uint8Array,
): ValidatedSvgPayload | null {
  if (bytes.length === 0 || bytes.length > MAX_SVG_IMAGE_BYTES) return null;
  if (
    typeof DOMParser === "undefined" ||
    typeof XMLSerializer === "undefined"
  ) {
    return null;
  }

  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }

  const doc = new DOMParser().parseFromString(text, "image/svg+xml");
  const root = doc.documentElement;
  if (
    !root ||
    root.localName.toLowerCase() !== "svg" ||
    doc.getElementsByTagName("parsererror").length > 0 ||
    doc.getElementsByTagNameNS("*", "parsererror").length > 0
  ) {
    return null;
  }

  // Reject document-level processing instructions (e.g. `<?xml-stylesheet?>`).
  for (const topNode of Array.from(doc.childNodes)) {
    if (topNode.nodeType === 7 /* Node.PROCESSING_INSTRUCTION_NODE */) {
      return null;
    }
  }

  let elementCount = 0;
  let useCount = 0;
  const stack: Element[] = [root];
  while (stack.length > 0) {
    const el = stack.pop()!;
    elementCount += 1;
    if (elementCount > MAX_SVG_ELEMENTS) {
      return null;
    }
    const tag = el.localName.toLowerCase();
    if (FORBIDDEN_SVG_ELEMENTS.has(tag)) {
      return null;
    }
    if (tag === "use") {
      useCount += 1;
      if (useCount > MAX_SVG_USE_ELEMENTS) {
        return null;
      }
    }
    for (const attr of Array.from(el.attributes)) {
      const name = attr.localName.toLowerCase();
      if (name.startsWith("on")) {
        return null;
      }
      if (name === "href" || name === "src") {
        if (!isSafeSvgHref(attr.value)) {
          return null;
        }
      }
      if (
        (name === "style" || /url\s*\(/i.test(attr.value)) &&
        hasUnsafeCssStyle(attr.value)
      ) {
        return null;
      }
    }
    if (tag === "style" && hasUnsafeCssStyle(el.textContent ?? "")) {
      return null;
    }
    for (const childNode of Array.from(el.childNodes)) {
      if (childNode.nodeType === 7 /* Node.PROCESSING_INSTRUCTION_NODE */) {
        return null;
      }
      if (childNode.nodeType === 1 /* Node.ELEMENT_NODE */) {
        stack.push(childNode as Element);
      }
    }
  }

  let naturalW = parseSvgNumericLength(root.getAttribute("width"));
  let naturalH = parseSvgNumericLength(root.getAttribute("height"));

  const viewBoxRaw = root.getAttribute("viewBox");
  let vbW: number | null = null;
  let vbH: number | null = null;
  if (viewBoxRaw) {
    const parts = viewBoxRaw
      .trim()
      .split(/[\s,]+/)
      .map((s) => Number.parseFloat(s));
    if (
      parts.length === 4 &&
      parts.every((n) => Number.isFinite(n)) &&
      parts[2]! > 0 &&
      parts[3]! > 0
    ) {
      vbW = parts[2]!;
      vbH = parts[3]!;
    }
  }

  if (naturalW === null && naturalH === null) {
    naturalW = vbW ?? 320;
    naturalH = vbH ?? 240;
  } else if (naturalW === null && naturalH !== null) {
    naturalW = vbW && vbH ? (naturalH * vbW) / vbH : naturalH;
  } else if (naturalH === null && naturalW !== null) {
    naturalH = vbW && vbH ? (naturalW * vbH) / vbW : naturalW;
  }

  const finalW = Math.max(16, Math.min(4096, Math.round(naturalW ?? 320)));
  const finalH = Math.max(16, Math.min(4096, Math.round(naturalH ?? 240)));

  // Guarantee valid SVG namespace on `root` BEFORE cloning/serializing so
  // browsers always render the stored SVG via `<img src="blob:...">`.
  if (!root.getAttribute("xmlns")) {
    root.setAttribute("xmlns", "http://www.w3.org/2000/svg");
  }

  // Clone with explicit numeric width/height so `viewBox`-only SVGs rasterize
  // deterministically across Chromium, Firefox, and WebKit.
  const rasterRoot = root.cloneNode(true) as Element;
  if (!rasterRoot.getAttribute("viewBox") && vbW === null && vbH === null) {
    rasterRoot.setAttribute("viewBox", `0 0 ${finalW} ${finalH}`);
  }
  rasterRoot.setAttribute("width", String(finalW));
  rasterRoot.setAttribute("height", String(finalH));

  const serializedRasterSvg = new XMLSerializer().serializeToString(rasterRoot);
  const serializedCleanSvg = new XMLSerializer().serializeToString(root);
  const cleanBytes = new TextEncoder().encode(serializedCleanSvg);

  return {
    svgBytes: cleanBytes,
    rasterSvgBlob: new Blob([serializedRasterSvg], {
      type: "image/svg+xml",
    }),
    naturalW: finalW,
    naturalH: finalH,
  };
}

function loadImageDimensionsViaObjectUrl(
  blob: Blob,
): Promise<{ readonly img: HTMLImageElement; readonly revoke: () => void }> {
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(blob);
    const img = new Image();
    img.decoding = "async";
    img.onload = () => {
      resolve({
        img,
        revoke: () => URL.revokeObjectURL(url),
      });
    };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error("Failed to decode image"));
    };
    img.src = url;
  });
}

async function rasterizeValidatedSvgToPng(
  validated: ValidatedSvgPayload,
): Promise<Blob> {
  const { img, revoke } = await loadImageDimensionsViaObjectUrl(
    validated.rasterSvgBlob,
  );
  try {
    const scale = Math.min(
      1,
      MAX_SVG_RASTER_DIM / Math.max(validated.naturalW, validated.naturalH, 1),
    );
    const canvasW = Math.max(16, Math.round(validated.naturalW * scale));
    const canvasH = Math.max(16, Math.round(validated.naturalH * scale));
    const canvas = document.createElement("canvas");
    canvas.width = canvasW;
    canvas.height = canvasH;
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      throw new Error("Canvas 2D context unavailable for SVG raster fallback");
    }
    ctx.drawImage(img, 0, 0, canvasW, canvasH);
    return await new Promise<Blob>((resolve, reject) => {
      canvas.toBlob((out) => {
        if (out) resolve(out);
        else reject(new Error("Failed to encode SVG raster PNG fallback"));
      }, "image/png");
    });
  } finally {
    revoke();
  }
}

async function measureRasterImage(
  blob: Blob,
): Promise<{ readonly naturalW: number; readonly naturalH: number }> {
  const { img, revoke } = await loadImageDimensionsViaObjectUrl(blob);
  try {
    const naturalW =
      Number.isFinite(img.naturalWidth) && img.naturalWidth > 0
        ? img.naturalWidth
        : 320;
    const naturalH =
      Number.isFinite(img.naturalHeight) && img.naturalHeight > 0
        ? img.naturalHeight
        : 240;
    return { naturalW, naturalH };
  } finally {
    revoke();
  }
}

function resolveAvailableImageWidthPt(
  session: TextDocSession,
  targetStoryId: string,
  activeSectionIndex: number,
): number {
  if (targetStoryId.startsWith(CELL_STORY_PREFIX)) {
    const parentCtx = locateActiveWordTable(session.ydoc, targetStoryId, null);
    if (parentCtx) {
      let cellW = 0;
      for (
        let c = parentCtx.anchorCell.startColIndex;
        c <= parentCtx.anchorCell.endColIndex;
        c += 1
      ) {
        cellW += parentCtx.snapshot.gridCols[c]?.width ?? 72;
      }
      return Math.max(72, Math.floor(cellW - 18));
    }
    return 180;
  }
  const sections = listDocumentSections(session.ydoc);
  const sec = sections[activeSectionIndex] ?? sections[0];
  if (!sec) return 440;
  const printable =
    sec.props.pageW -
    sec.props.marginLeft -
    sec.props.marginRight -
    sec.props.gutter;
  return Math.max(144, Math.floor(printable - 16));
}

function fitDimensionsPt(
  naturalW: number,
  naturalH: number,
  maxWidthPt: number,
): { readonly widthPt: number; readonly heightPt: number } {
  const rawW = Math.max(16, naturalW * PX_TO_PT);
  const rawH = Math.max(16, naturalH * PX_TO_PT);
  const scale = rawW > maxWidthPt ? maxWidthPt / rawW : 1;
  const widthPt = clampDrawingDimensionPt(
    Math.round(rawW * scale * 10) / 10,
    144,
  );
  const heightPt = clampDrawingDimensionPt(
    Math.round(rawH * scale * 10) / 10,
    108,
  );
  return { widthPt, heightPt };
}

function stripFileExtension(fileName: string): string {
  const trimmed = fileName.trim();
  if (!trimmed) return "";
  return trimmed.replace(/\.[^./\\]+$/, "").trim();
}

interface CapturedInsertionAnchor {
  readonly storyId: string;
  readonly blockId: string;
  readonly offset: number;
  readonly anchorRelPos: Record<string, unknown> | null;
  readonly replaceRange: {
    readonly storyId: string;
    readonly anchorBlockId: string;
    readonly anchorOffset: number;
    readonly anchorRelPos: Record<string, unknown> | null;
    readonly focusBlockId: string;
    readonly focusOffset: number;
    readonly focusRelPos: Record<string, unknown> | null;
  } | null;
}

function captureInsertionAnchor(
  session: TextDocSession,
  selection: TextDocSelection | null,
  fallbackStoryId: string,
): CapturedInsertionAnchor | null {
  if (selection?.kind === "text") {
    const anchorBlk = session.getBlock(
      selection.storyId,
      selection.anchor.blockId,
    );
    const focusBlk = session.getBlock(
      selection.storyId,
      selection.focus.blockId,
    );
    if (anchorBlk?.kind === "para" && focusBlk?.kind === "para") {
      const collapsed = isCollapsedWordSelection(selection);
      return {
        storyId: selection.storyId,
        blockId: selection.focus.blockId,
        offset: selection.focus.offset,
        anchorRelPos: createParagraphRelPos(
          session.ydoc,
          selection.storyId,
          selection.focus.blockId,
          selection.focus.offset,
        ),
        replaceRange: collapsed
          ? null
          : {
              storyId: selection.storyId,
              anchorBlockId: selection.anchor.blockId,
              anchorOffset: selection.anchor.offset,
              anchorRelPos: createParagraphRelPos(
                session.ydoc,
                selection.storyId,
                selection.anchor.blockId,
                selection.anchor.offset,
              ),
              focusBlockId: selection.focus.blockId,
              focusOffset: selection.focus.offset,
              focusRelPos: createParagraphRelPos(
                session.ydoc,
                selection.storyId,
                selection.focus.blockId,
                selection.focus.offset,
              ),
            },
      };
    }
  }

  if (selection?.kind === "object") {
    const blk = session.getBlock(selection.storyId, selection.blockId);
    if (blk?.kind === "para") {
      const nextOffset = Math.min(blk.text.length, selection.offset + 1);
      return {
        storyId: selection.storyId,
        blockId: selection.blockId,
        offset: nextOffset,
        anchorRelPos: createParagraphRelPos(
          session.ydoc,
          selection.storyId,
          selection.blockId,
          nextOffset,
        ),
        replaceRange: null,
      };
    }
  }

  if (selection?.kind === "tableCells") {
    const ctx = locateActiveWordTable(session.ydoc, fallbackStoryId, selection);
    if (ctx) {
      const firstPara = session
        .getOrderedBlocks(ctx.anchorCell.storyId)
        .find((b): b is TextDocParaBlock => b.kind === "para");
      if (firstPara) {
        return {
          storyId: ctx.anchorCell.storyId,
          blockId: firstPara.blockId,
          offset: firstPara.text.length,
          anchorRelPos: createParagraphRelPos(
            session.ydoc,
            ctx.anchorCell.storyId,
            firstPara.blockId,
            firstPara.text.length,
          ),
          replaceRange: null,
        };
      }
    }
  }

  const storyId = fallbackStoryId || BODY_STORY_ID;
  const blocks = listOrderedStoryBlocks(session.ydoc, storyId);
  const paras = blocks.filter((b): b is TextDocParaBlock => b.kind === "para");
  const lastPara = paras[paras.length - 1];
  if (!lastPara) return null;
  return {
    storyId,
    blockId: lastPara.blockId,
    offset: lastPara.text.length,
    anchorRelPos: createParagraphRelPos(
      session.ydoc,
      storyId,
      lastPara.blockId,
      lastPara.text.length,
    ),
    replaceRange: null,
  };
}

interface WorkspaceBlobUploader {
  readonly id: string;
  readonly meta: Parameters<
    WorkspacesService["getWorkspaceFlavourProvider"]
  >[0];
  readonly docCollection: {
    readonly blobSync: {
      set(blob: Blob): Promise<string>;
    };
  };
  readonly engine: {
    readonly blob: {
      upload(key: string): Promise<boolean>;
    };
  };
}

interface PreparedUploadImage {
  readonly blobKey: string;
  readonly svgBlobKey?: string;
  readonly widthPt: number;
  readonly heightPt: number;
  readonly alt: string;
}

interface InsertedImageTarget {
  readonly storyId: string;
  readonly blockId: string;
  readonly objId: string;
  readonly offset: number;
}

/**
 * Shared image upload & CRDT insertion hook backed by workspace blob storage
 * (`blobKey` + optional validated `meta.svgImages` SVG pair with PNG fallback),
 * `Y.RelativePosition`-safe async anchoring, concurrent-upload tracking, and
 * fail-closed blob compensation on error.
 */
export function useTextDocImageUploader(
  session: TextDocSession | null,
  activeStoryId: string,
  activeSectionIndex: number,
  readonly: boolean,
) {
  const t = useI18n();
  const workspaceService = useServiceOptional(WorkspaceService);
  const workspacesService = useServiceOptional(WorkspacesService);
  const inFlightCountRef = useRef(0);
  const [uploading, setUploading] = useState(false);

  const disabled = !session || readonly || session.readonly;
  const activeStoryRef = useRef(activeStoryId);
  activeStoryRef.current = activeStoryId;
  const activeSectionRef = useRef(activeSectionIndex);
  activeSectionRef.current = activeSectionIndex;
  const disabledRef = useRef(disabled);
  disabledRef.current = disabled;

  const compensateBlobs = useCallback(
    async (
      workspace: WorkspaceBlobUploader,
      keys: readonly string[],
    ): Promise<void> => {
      if (keys.length === 0 || !workspacesService) return;
      const provider = workspacesService.getWorkspaceFlavourProvider(
        workspace.meta,
      );
      if (!provider) return;
      await Promise.allSettled(
        keys.map((key) => provider.deleteBlob(workspace.id, key, false)),
      );
    },
    [workspacesService],
  );

  const uploadAndInsertFiles = useCallback(
    async (
      files: readonly File[],
      explicitSelection?: TextDocSelection | null,
    ): Promise<boolean> => {
      if (!session || disabledRef.current || files.length === 0) return false;
      const workspace = workspaceService?.workspace as
        WorkspaceBlobUploader | undefined;
      if (!workspace) {
        notify.error({
          title: t["com.myoxus.text-doc.image.upload-failed"](),
        });
        return false;
      }

      const initialSelection =
        explicitSelection !== undefined ? explicitSelection : session.selection;
      const captured = captureInsertionAnchor(
        session,
        initialSelection,
        activeStoryRef.current,
      );
      if (!captured) return false;

      const maxWidthPt = resolveAvailableImageWidthPt(
        session,
        captured.storyId,
        activeSectionRef.current,
      );

      inFlightCountRef.current += 1;
      setUploading(true);
      let unsupportedCount = 0;
      let failedCount = 0;
      const prepared: PreparedUploadImage[] = [];
      const uploadedKeys: string[] = [];

      try {
        for (const file of files) {
          if (file.size <= 0 || file.size > MAX_RASTER_IMAGE_BYTES) {
            unsupportedCount += 1;
            continue;
          }
          const buf = await file.arrayBuffer();
          const bytes = new Uint8Array(buf);
          const sniffed = sniffSafeImageBytes(bytes);
          if (!sniffed) {
            unsupportedCount += 1;
            continue;
          }

          if (sniffed.kind === "svg") {
            const validatedSvg = validateSafeSvgBytes(bytes);
            if (!validatedSvg) {
              unsupportedCount += 1;
              continue;
            }
            const itemKeys: string[] = [];
            try {
              const pngBlob = await rasterizeValidatedSvgToPng(validatedSvg);
              const rasterBlobKey =
                await workspace.docCollection.blobSync.set(pngBlob);
              itemKeys.push(rasterBlobKey);
              await workspace.engine.blob.upload(rasterBlobKey);

              let svgBlobKey: string | undefined;
              let candidateSvgKey: string | null = null;
              try {
                const svgCopy = new Uint8Array(
                  validatedSvg.svgBytes.byteLength,
                );
                svgCopy.set(validatedSvg.svgBytes);
                const cleanSvgBlob = new Blob([svgCopy], {
                  type: "image/svg+xml",
                });
                candidateSvgKey =
                  await workspace.docCollection.blobSync.set(cleanSvgBlob);
                await workspace.engine.blob.upload(candidateSvgKey);
                svgBlobKey = candidateSvgKey;
                itemKeys.push(candidateSvgKey);
              } catch {
                // Compensate any locally created SVG blob if remote upload fails,
                // and keep the crisp PNG raster fallback rather than failing insert.
                if (candidateSvgKey) {
                  await compensateBlobs(workspace, [candidateSvgKey]);
                }
                svgBlobKey = undefined;
              }

              uploadedKeys.push(...itemKeys);
              const { widthPt, heightPt } = fitDimensionsPt(
                validatedSvg.naturalW,
                validatedSvg.naturalH,
                maxWidthPt,
              );
              prepared.push({
                blobKey: rasterBlobKey,
                svgBlobKey,
                widthPt,
                heightPt,
                alt: stripFileExtension(file.name),
              });
            } catch {
              await compensateBlobs(workspace, itemKeys);
              failedCount += 1;
            }
            continue;
          }

          const itemKeys: string[] = [];
          try {
            const typedBlob = new Blob([bytes], { type: sniffed.mime });
            const { naturalW, naturalH } = await measureRasterImage(typedBlob);
            const blobKey =
              await workspace.docCollection.blobSync.set(typedBlob);
            itemKeys.push(blobKey);
            await workspace.engine.blob.upload(blobKey);
            uploadedKeys.push(blobKey);
            const { widthPt, heightPt } = fitDimensionsPt(
              naturalW,
              naturalH,
              maxWidthPt,
            );
            prepared.push({
              blobKey,
              widthPt,
              heightPt,
              alt: stripFileExtension(file.name),
            });
          } catch {
            await compensateBlobs(workspace, itemKeys);
            failedCount += 1;
          }
        }

        if (prepared.length === 0) {
          if (unsupportedCount > 0) {
            notify.error({
              title: t["com.myoxus.text-doc.image.unsupported"](),
            });
          } else if (failedCount > 0) {
            notify.error({
              title: t["com.myoxus.text-doc.image.upload-failed"](),
            });
          }
          return false;
        }

        if (disabledRef.current || session.readonly) {
          await compensateBlobs(workspace, uploadedKeys);
          return false;
        }

        let lastInserted: InsertedImageTarget | null = null;
        try {
          lastInserted = session.transactLocal<InsertedImageTarget | null>(
            () => {
              let targetStoryId = captured.storyId;
              let targetBlockId = captured.blockId;
              let cursorOffset = captured.offset;

              if (captured.replaceRange) {
                const rr = captured.replaceRange;
                const aBlk = session.getBlock(rr.storyId, rr.anchorBlockId);
                const fBlk = session.getBlock(rr.storyId, rr.focusBlockId);
                if (aBlk?.kind === "para" && fBlk?.kind === "para") {
                  const resolvedAnchor =
                    (rr.anchorRelPos
                      ? resolveParagraphRelPos(
                          session.ydoc,
                          rr.storyId,
                          rr.anchorBlockId,
                          rr.anchorRelPos,
                        )
                      : null) ?? rr.anchorOffset;
                  const resolvedFocus =
                    (rr.focusRelPos
                      ? resolveParagraphRelPos(
                          session.ydoc,
                          rr.storyId,
                          rr.focusBlockId,
                          rr.focusRelPos,
                        )
                      : null) ?? rr.focusOffset;
                  const collapsed = deleteTextSelectionInSession(
                    session,
                    rr.storyId,
                    {
                      kind: "text",
                      storyId: rr.storyId,
                      anchor: {
                        blockId: rr.anchorBlockId,
                        offset: Math.min(aBlk.text.length, resolvedAnchor),
                      },
                      focus: {
                        blockId: rr.focusBlockId,
                        offset: Math.min(fBlk.text.length, resolvedFocus),
                      },
                    },
                  );
                  targetStoryId = rr.storyId;
                  targetBlockId = collapsed.blockId;
                  cursorOffset = collapsed.offset;
                } else {
                  const fallback = captureInsertionAnchor(
                    session,
                    null,
                    activeStoryRef.current,
                  );
                  if (!fallback) return null;
                  targetStoryId = fallback.storyId;
                  targetBlockId = fallback.blockId;
                  cursorOffset = fallback.offset;
                }
              } else {
                const existingBlk = session.getBlock(
                  targetStoryId,
                  targetBlockId,
                );
                if (existingBlk?.kind === "para") {
                  const resolved =
                    (captured.anchorRelPos
                      ? resolveParagraphRelPos(
                          session.ydoc,
                          targetStoryId,
                          targetBlockId,
                          captured.anchorRelPos,
                        )
                      : null) ?? cursorOffset;
                  cursorOffset = Math.min(existingBlk.text.length, resolved);
                } else {
                  const fallback = captureInsertionAnchor(
                    session,
                    null,
                    activeStoryRef.current,
                  );
                  if (!fallback) return null;
                  targetStoryId = fallback.storyId;
                  targetBlockId = fallback.blockId;
                  cursorOffset = fallback.offset;
                }
              }

              let latest: InsertedImageTarget | null = null;
              for (const item of prepared) {
                const inserted = insertWordImage(
                  session.ydoc,
                  targetStoryId,
                  targetBlockId,
                  cursorOffset,
                  {
                    blobKey: item.blobKey,
                    svgBlobKey: item.svgBlobKey,
                    widthPt: item.widthPt,
                    heightPt: item.heightPt,
                    alt: item.alt || undefined,
                    origin: session.localOrigin,
                  },
                );
                latest = {
                  storyId: targetStoryId,
                  blockId: targetBlockId,
                  objId: inserted.objId,
                  offset: inserted.offset,
                };
                cursorOffset = inserted.offset + 1;
              }
              return latest;
            },
          );
        } catch {
          await compensateBlobs(workspace, uploadedKeys);
          notify.error({
            title: t["com.myoxus.text-doc.image.upload-failed"](),
          });
          return false;
        }

        if (!lastInserted) {
          await compensateBlobs(workspace, uploadedKeys);
          return false;
        }

        session.commitSelection({
          kind: "object",
          storyId: lastInserted.storyId,
          blockId: lastInserted.blockId,
          objId: lastInserted.objId,
          offset: lastInserted.offset,
        });

        if (unsupportedCount > 0) {
          notify.warning({
            title: t["com.myoxus.text-doc.image.unsupported"](),
          });
        } else if (failedCount > 0) {
          notify.warning({
            title: t["com.myoxus.text-doc.image.upload-failed"](),
          });
        }

        return true;
      } finally {
        inFlightCountRef.current = Math.max(0, inFlightCountRef.current - 1);
        if (inFlightCountRef.current === 0) {
          setUploading(false);
        }
      }
    },
    [compensateBlobs, session, t, workspaceService],
  );

  return {
    uploading,
    disabled,
    uploadAndInsertFiles,
  };
}

/**
 * Always-mounted hook registering `session.registerPasteImageHook` at the
 * `TextDocWorkspaceSurface` level so clipboard image paste & drag-drop work
 * on every ribbon tab (including under Mantine 9 `<Activity mode="hidden">`).
 */
export function useTextDocImagePasteHook(
  session: TextDocSession | null,
  activeStoryId: string,
  activeSectionIndex: number,
  readonly: boolean,
): void {
  const { disabled, uploadAndInsertFiles } = useTextDocImageUploader(
    session,
    activeStoryId,
    activeSectionIndex,
    readonly,
  );
  const disabledRef = useRef(disabled);
  disabledRef.current = disabled;

  useEffect(() => {
    if (!session) return;
    return session.registerPasteImageHook(async (event) => {
      if (disabledRef.current || event.files.length === 0) return false;
      return uploadAndInsertFiles(event.files, event.selection);
    });
  }, [session, uploadAndInsertFiles]);
}

/**
 * Insert -> Image ribbon group (`WD-08b-2`) providing multi-file upload into
 * workspace blob storage (`blobKey` + optional validated `meta.svgImages` pair).
 */
export function TextDocInsertImageGroup({
  session,
  activeStoryId,
  activeSectionIndex,
  readonly,
}: TextDocInsertGroupProps) {
  const t = useI18n();
  const fileInputRef = useRef<HTMLInputElement>(null);
  const { uploading, disabled, uploadAndInsertFiles } = useTextDocImageUploader(
    session,
    activeStoryId,
    activeSectionIndex,
    readonly,
  );

  const handleFileChange = (event: ChangeEvent<HTMLInputElement>) => {
    const fileList = event.target.files;
    if (!fileList || fileList.length === 0) return;
    const files = Array.from(fileList);
    event.target.value = "";
    void uploadAndInsertFiles(files);
  };

  return (
    <ToolbarRibbonGroup label={t["com.myoxus.text-doc.object.image"]()}>
      <input
        ref={fileInputRef}
        type="file"
        accept={ACCEPTED_IMAGE_ATTR}
        multiple
        hidden
        data-testid="text-doc-insert-image-input"
        onChange={handleFileChange}
      />
      <Button
        size="compact"
        variant="plain"
        prefix={<ImageIcon />}
        disabled={disabled || uploading}
        aria-busy={uploading}
        data-testid="text-doc-insert-image-btn"
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          if (disabled || uploading) return;
          fileInputRef.current?.click();
        }}
      >
        {uploading
          ? t["com.myoxus.text-doc.image.uploading"]()
          : t["com.myoxus.text-doc.image.insert"]()}
      </Button>
    </ToolbarRibbonGroup>
  );
}
