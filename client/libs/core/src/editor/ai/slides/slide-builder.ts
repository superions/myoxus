// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  EdgelessFrameManager,
  EdgelessFrameManagerIdentifier,
} from "@virgultum/editor/blocks/frame";
import { createTemplateJob } from "@virgultum/editor/gfx/template";
import { Bound } from "@virgultum/editor/global/gfx";
import { FontFamily, type FrameBlockModel } from "@virgultum/editor/model";
import type { EditorHost } from "@virgultum/editor/std";
import {
  generateKeyBetweenV2,
  GfxControllerIdentifier,
} from "@virgultum/editor/std/gfx";
import { nanoid } from "@virgultum/editor/store";
import { z } from "zod";

import { getSurfaceElementFromEditor } from "../engine/editor-context";
import { AIProvider } from "../engine/runtime";
import { SLIDE_BACKGROUND_URLS } from "./slide-backgrounds";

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

function parseMarkdownBulletFallback(cleaned: string): SlideSpec[] {
  const roots: BulletNode[] = [];
  const stack: Array<{ indent: number; node: BulletNode }> = [];

  for (const rawLine of cleaned.split(/\r?\n/)) {
    const match = rawLine.match(/^(\s*)(?:[-*+]|\d+\.)\s+(.+)$/);
    if (!match) continue;
    const indent = match[1]!.replace(/\t/g, "  ").length;
    const text = match[2]!.trim();
    if (!text) continue;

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

/**
 * Parses streamed or completed presentation output into typed {@link SlideSpec}
 * items. Accepts canonical server NDJSON slide lines first, then JSON array/object
 * envelopes, and finally a deterministic indented-markdown bullet outline fallback.
 * Returns `[]` when no valid slides exist.
 */
export function parseSlideDeckOutline(raw: string): SlideSpec[] {
  const cleaned = stripCodeFences(raw);
  if (!cleaned) return [];

  // 1. Canonical NDJSON: one JSON slide object per line.
  const ndjsonEntries: Array<z.infer<typeof SlideLineSchema>> = [];
  for (const rawLine of cleaned.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line.startsWith("{")) continue;
    try {
      const parsed = SlideLineSchema.safeParse(JSON.parse(line));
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

  // 2. Whole-document JSON array or `{ slides: [...] }` fallback.
  if (cleaned.startsWith("[") || cleaned.startsWith("{")) {
    try {
      const json: unknown = JSON.parse(cleaned);
      const asArray = SlideArraySchema.safeParse(json);
      if (asArray.success && asArray.data.length > 0) {
        return toSlideSpecs(asArray.data);
      }
      const asEnvelope = SlideDeckEnvelopeSchema.safeParse(json);
      if (asEnvelope.success && asEnvelope.data.slides.length > 0) {
        return toSlideSpecs(asEnvelope.data.slides);
      }
    } catch {
      // Incomplete JSON or non-JSON content falls through to bullet outline.
    }
  }

  // 3. Deterministic indented-markdown bullet outline fallback.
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
    color: TEXT_COLOR,
    fontSize,
    fontFamily: TEXT_FONT,
    fontWeight,
    fontStyle: "normal",
    textAlign: "left",
    hasMaxWidth: true,
  };
}

function createImageBlock(
  id: string,
  sourceId: string,
  index: string,
  rect: Rect,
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
    },
    children: [],
  };
}

function backgroundForSectionCount(count: number): string {
  if (count >= 4) return SLIDE_BACKGROUND_URLS.fourSections;
  if (count === 3) return SLIDE_BACKGROUND_URLS.threeSections;
  return SLIDE_BACKGROUND_URLS.twoSections;
}

/**
 * Programmatically builds a single Virgultum canvas slide frame snapshot.
 * Background artwork uses local SVG data URLs; optional section photos hydrate
 * through `AIProvider.photoEngine` and degrade cleanly when unavailable.
 */
export async function buildSlideTemplate(
  spec: SlideSpec,
  presentationIndex?: string,
): Promise<BuiltSlide> {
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
) {
  const gfx = host.std.get(GfxControllerIdentifier);
  const contents: SlideTemplatePayload[] = [];
  const allImages: SlideAsset[][] = [];
  const insertedFrameIds: string[] = [];
  const root = host.store.root;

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

  return {
    process: async (answer: string) => {
      ensureDestination();
      const parsedSlides = parseSlideDeckOutline(answer);
      if (parsedSlides.length === 0) {
        throw new Error("No valid slides to insert");
      }

      let anchorKey = resolveLastPresentationIndex();
      host.store.captureSync();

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
        );

        if (images.length) {
          await Promise.all(
            images.map(async ({ id, url }) => {
              const response = await fetch(url);
              const blob = await response.blob();
              transformer.assets.set(id, blob);
            }),
          );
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
