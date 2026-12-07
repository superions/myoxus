// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type {
  PresentationLayoutElementSnapshot,
  PresentationLayoutRichChildSnapshot,
  PresentationLayoutSnapshot,
  PresentationTemplateApplyPayload,
} from "@virgultum/editor/fragments/frame-panel";
import type { DeckRole, PresentationDeckMeta } from "@virgultum/editor/std/gfx";
import {
  applyUpdate,
  Doc as YDoc,
  encodeStateAsUpdate,
  Array as YArray,
  Map as YMap,
  Text as YText,
} from "yjs";

import type {
  PresentationLayoutsPayload,
  WorkspacePresentationTemplateDescriptor,
} from "./template-doc";

const FRAME_HORIZONTAL_GAP = 160;

export interface MaterializedPresentationDeck {
  update: Uint8Array;
  assets: Array<{ key: string; blob: Blob }>;
  slideCount: number;
}

export function decodeBase64ToBytes(base64: string): Uint8Array {
  const normalized = base64.replace(/\s+/g, "");
  if (typeof atob === "function") {
    const binary = atob(normalized);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    return bytes;
  }
  return new Uint8Array(Buffer.from(normalized, "base64"));
}

function parseXywh(value: unknown): [number, number, number, number] | null {
  if (typeof value !== "string") return null;
  try {
    const parsed = JSON.parse(value);
    if (
      Array.isArray(parsed) &&
      parsed.length === 4 &&
      parsed.every((n) => typeof n === "number" && Number.isFinite(n))
    ) {
      return [parsed[0], parsed[1], parsed[2], parsed[3]];
    }
  } catch {
    return null;
  }
  return null;
}

function formatXywh(x: number, y: number, w: number, h: number): string {
  return JSON.stringify([x, y, w, h]);
}

function formatSlideNumberText(
  existing: string,
  index: number,
  total: number,
): string {
  const trimmed = existing.trim();
  if (trimmed === "" || trimmed === "#" || trimmed === "<#>") {
    return String(index);
  }
  const ofMatch =
    /^([^\d]*?)(\d+)(\s*(?:\/|of|von|sur|de)\s*)(\d+)([^\d]*)$/i.exec(existing);
  if (ofMatch) {
    return `${ofMatch[1]}${index}${ofMatch[3]}${total}${ofMatch[5]}`;
  }
  const singleMatch = /^([^\d]*?)(\d+)([^\d]*)$/.exec(existing);
  if (singleMatch) {
    return `${singleMatch[1]}${index}${singleMatch[3]}`;
  }
  return existing;
}

function replaceYTextContent(yText: YText, value: string): void {
  if (yText.toString() === value) return;
  const firstAttrs = (
    yText.toDelta() as Array<{
      insert?: unknown;
      attributes?: Record<string, unknown>;
    }>
  ).find((op) => typeof op.insert === "string" && op.attributes)?.attributes;
  if (yText.length > 0) {
    yText.delete(0, yText.length);
  }
  if (value.length > 0) {
    if (firstAttrs) {
      yText.insert(0, value, firstAttrs);
    } else {
      yText.insert(0, value);
    }
  }
}

function buildPresentationDeckMeta(
  payload: PresentationLayoutsPayload,
  descriptor: Pick<
    WorkspacePresentationTemplateDescriptor,
    "slug" | "version" | "title"
  >,
): PresentationDeckMeta {
  const transitionType = normalizeTransitionType(
    payload.presentation.defaultTransition?.type,
  );
  const transitionDirection = normalizeTransitionDirection(
    payload.presentation.defaultTransition?.direction,
  );
  return {
    templateId: descriptor.slug,
    templateVersion: descriptor.version,
    aspectRatio: normalizeAspectRatio(payload.presentation.aspectRatio),
    slideSize: {
      width: payload.presentation.slideSize.width,
      height: payload.presentation.slideSize.height,
    },
    theme: {
      primaryColor: payload.presentation.theme.accent,
      accentColor: payload.presentation.theme.accent,
      backgroundColor: payload.presentation.theme.background,
      textColor: payload.presentation.theme.foreground,
      ...(payload.presentation.theme.headingFont
        ? { headingFont: payload.presentation.theme.headingFont }
        : {}),
      bodyFont: payload.presentation.theme.primaryFont,
    },
    ...(transitionType
      ? {
          defaultTransition: {
            type: transitionType,
            durationMs:
              payload.presentation.defaultTransition?.durationMs ?? 400,
            ...(transitionDirection ? { direction: transitionDirection } : {}),
          },
        }
      : {}),
  };
}

function shiftConnectorEndpoint(
  endpoint: unknown,
  dx: number,
  dy: number,
): void {
  if (!endpoint || (dx === 0 && dy === 0)) return;
  if (endpoint instanceof YMap) {
    if (endpoint.get("id")) return;
    const pos = endpoint.get("position");
    if (
      Array.isArray(pos) &&
      pos.length === 2 &&
      typeof pos[0] === "number" &&
      typeof pos[1] === "number"
    ) {
      endpoint.set("position", [pos[0] + dx, pos[1] + dy]);
    }
    return;
  }
  if (typeof endpoint === "object") {
    const rec = endpoint as { id?: unknown; position?: unknown };
    if (rec.id) return;
    if (
      Array.isArray(rec.position) &&
      rec.position.length === 2 &&
      typeof rec.position[0] === "number" &&
      typeof rec.position[1] === "number"
    ) {
      rec.position = [rec.position[0] + dx, rec.position[1] + dy];
    }
  }
}

function sequentialPresentationIndex(position: number): string {
  // Deterministic lexicographically sorted fractional-style keys (`a0`, `a1`, ...).
  return position < 10
    ? `a${position}`
    : `a9${String(position).padStart(4, "0")}`;
}

function pickInitialFrameIds(
  orderedFrames: Array<{ id: string; slideLayout: string | null }>,
  payload: PresentationLayoutsPayload,
): string[] {
  if (orderedFrames.length <= 2) {
    return orderedFrames.map((f) => f.id);
  }
  const roleByLayoutId = new Map(
    payload.presentation.layouts.map((layout) => [
      layout.id.toLowerCase(),
      layout.role.toLowerCase(),
    ]),
  );
  const findByLayoutOrRole = (target: string, exclude?: string) =>
    orderedFrames.find((frame) => {
      if (frame.id === exclude) return false;
      const layout = frame.slideLayout?.toLowerCase() ?? "";
      const role = roleByLayoutId.get(layout) ?? "";
      return layout === target || role === target;
    });

  const picked: string[] = [];
  const titleFrame = findByLayoutOrRole("title") ?? orderedFrames[0];
  if (titleFrame) {
    picked.push(titleFrame.id);
  }
  const contentFrame =
    findByLayoutOrRole("content", picked[0]) ??
    orderedFrames.find((frame) => frame.id !== picked[0]);
  if (contentFrame) {
    picked.push(contentFrame.id);
  }
  return picked;
}

/**
 * Materializes a fresh Edgeless presentation Yjs update containing the initial
 * Title + Content slides from a template's layout payload, with bound
 * `presentationDeckMeta`, sequential `presentationIndex`, valid
 * `childElementIds`, and synchronized live slide numbers.
 */
function collectNestedFrameIds(
  blocks: YMap<YMap<unknown>>,
  elementsMap: YMap<YMap<unknown>> | undefined,
): Set<string> {
  const nestedFrameIds = new Set<string>();
  const visitContainer = (
    ownerFrameId: string,
    childId: string,
    visited: Set<string>,
  ) => {
    if (childId === ownerFrameId || visited.has(childId)) return;
    visited.add(childId);
    const childBlock = blocks.get(childId);
    if (childBlock?.get("sys:flavour") === "myoxus:frame") {
      nestedFrameIds.add(childId);
      return;
    }
    const element = elementsMap?.get(childId);
    if (element?.get("type") === "group") {
      const groupChildren = element.get("children");
      if (groupChildren instanceof YMap) {
        groupChildren.forEach((included, nestedId) => {
          if (included) visitContainer(ownerFrameId, nestedId, visited);
        });
      }
    }
  };
  blocks.forEach((block, id) => {
    if (block.get("sys:flavour") !== "myoxus:frame") return;
    const childMap = block.get("prop:childElementIds");
    if (!(childMap instanceof YMap)) return;
    const visited = new Set<string>();
    childMap.forEach((included, childId) => {
      if (included) visitContainer(id, childId, visited);
    });
  });
  return nestedFrameIds;
}

export function materializeInitialPresentationDeck(
  payload: PresentationLayoutsPayload,
  descriptor: Pick<
    WorkspacePresentationTemplateDescriptor,
    "slug" | "version" | "title"
  >,
  options?: { title?: string },
): MaterializedPresentationDeck {
  const doc = new YDoc();
  try {
    applyUpdate(doc, decodeBase64ToBytes(payload.yjsUpdateBase64));

    const blocks = doc.getMap<YMap<unknown>>("blocks");
    let pageBlock: YMap<unknown> | null = null;
    let surfaceBlock: YMap<unknown> | null = null;
    const frames: Array<{
      id: string;
      block: YMap<unknown>;
      presentationIndex: string;
      slideLayout: string | null;
      order: number;
    }> = [];

    let orderCounter = 0;
    const allFrames: typeof frames = [];
    blocks.forEach((block, id) => {
      const flavour = block.get("sys:flavour");
      if (flavour === "myoxus:page") {
        pageBlock = block;
      } else if (flavour === "myoxus:surface") {
        surfaceBlock = block;
      } else if (flavour === "myoxus:frame") {
        const presIdx = block.get("prop:presentationIndex");
        const slideLayout = block.get("prop:slideLayout");
        allFrames.push({
          id,
          block,
          presentationIndex:
            typeof presIdx === "string" && presIdx.length > 0
              ? presIdx
              : `z${String(orderCounter).padStart(4, "0")}`,
          slideLayout: typeof slideLayout === "string" ? slideLayout : null,
          order: orderCounter++,
        });
      }
    });

    if (!pageBlock || !surfaceBlock) {
      throw new Error(
        "Presentation template payload is missing page or surface block",
      );
    }

    const surface = surfaceBlock as YMap<unknown>;
    const page = pageBlock as YMap<unknown>;
    const boxedElements = surface.get("prop:elements") as
      YMap<unknown> | undefined;
    const elementsMap = boxedElements?.get("value") as
      YMap<YMap<unknown>> | undefined;

    const nestedFrameIds = collectNestedFrameIds(blocks, elementsMap);
    for (const candidate of allFrames) {
      if (!nestedFrameIds.has(candidate.id)) {
        frames.push(candidate);
      }
    }
    if (frames.length === 0 && allFrames.length > 0) {
      frames.push(...allFrames);
    }

    frames.sort(
      (a, b) =>
        (a.presentationIndex < b.presentationIndex
          ? -1
          : a.presentationIndex > b.presentationIndex
            ? 1
            : 0) || a.order - b.order,
    );

    const topLevelFrameIds = new Set(frames.map((frame) => frame.id));
    const keepFrameIds = pickInitialFrameIds(frames, payload);
    const keepFrameSet = new Set(keepFrameIds);

    const keepBlockIds = new Set<string>();
    const keepElementIds = new Set<string>();
    const frameChildrenByFrame = new Map<string, string[]>();

    // Keep root page, surface, and all kept slide frames pre-seeded so no slide
    // traversal can walk through another top-level slide under cycles or nested groups.
    blocks.forEach((block, id) => {
      if (block === page || block === surface) {
        keepBlockIds.add(id);
      }
    });
    for (const frameId of keepFrameIds) {
      keepBlockIds.add(frameId);
    }

    const collectElementTree = (elementId: string, into: Set<string>) => {
      if (keepElementIds.has(elementId)) {
        return;
      }
      const element = elementsMap?.get(elementId);
      if (!element) return;
      keepElementIds.add(elementId);
      into.add(elementId);
      if (element.get("type") === "group") {
        const groupChildren = element.get("children");
        if (groupChildren instanceof YMap) {
          groupChildren.forEach((included, nestedId) => {
            if (!included || topLevelFrameIds.has(nestedId)) return;
            collectElementTree(nestedId, into);
            if (blocks.has(nestedId)) {
              collectBlockTree(nestedId, into);
            }
          });
        }
      }
    };

    const collectBlockTree = (blockId: string, into?: Set<string>) => {
      if (keepBlockIds.has(blockId) || topLevelFrameIds.has(blockId)) return;
      const block = blocks.get(blockId);
      if (!block) return;
      keepBlockIds.add(blockId);
      if (into) {
        into.add(blockId);
      }
      const children = block.get("sys:children");
      if (children instanceof YArray) {
        for (const childId of children.toArray()) {
          if (typeof childId === "string") {
            collectBlockTree(childId, into);
          }
        }
      }
      // Preserve canvas children owned by nested container blocks such as
      // `myoxus:mermaid` or nested `myoxus:frame` blocks on kept slides.
      const nestedChildElements = block.get("prop:childElementIds");
      if (nestedChildElements instanceof YMap) {
        nestedChildElements.forEach((included, nestedId) => {
          if (!included) return;
          if (blocks.has(nestedId)) {
            collectBlockTree(nestedId, into);
          } else if (elementsMap?.has(nestedId)) {
            collectElementTree(nestedId, into ?? new Set<string>());
          }
        });
      }
    };

    for (const frameId of keepFrameIds) {
      const frameBlock = blocks.get(frameId);
      const childIds = new Set<string>();
      const childMap = frameBlock?.get("prop:childElementIds");
      if (childMap instanceof YMap) {
        childMap.forEach((included, childId) => {
          if (!included) return;
          if (blocks.has(childId)) {
            collectBlockTree(childId, childIds);
          } else if (elementsMap?.has(childId)) {
            collectElementTree(childId, childIds);
          }
        });
      }
      frameChildrenByFrame.set(frameId, Array.from(childIds));
    }

    doc.transact(() => {
      // Set presentation title on root page.
      const deckTitle = options?.title?.trim() || descriptor.title;
      const existingTitle = page.get("prop:title");
      if (existingTitle instanceof YText) {
        replaceYTextContent(existingTitle, deckTitle);
      } else {
        page.set("prop:title", new YText(deckTitle));
      }

      // Bind canonical presentationDeckMeta on surface.
      surface.set(
        "prop:presentationDeckMeta",
        buildPresentationDeckMeta(payload, descriptor),
      );

      // Remove unkept blocks.
      const blockIdsToDelete: string[] = [];
      blocks.forEach((_block, id) => {
        if (!keepBlockIds.has(id)) {
          blockIdsToDelete.push(id);
        }
      });
      for (const id of blockIdsToDelete) {
        blocks.delete(id);
      }

      // Prune page and surface sys:children to only kept blocks.
      for (const container of [page, surface]) {
        const containerChildren = container.get("sys:children");
        if (containerChildren instanceof YArray) {
          for (let i = containerChildren.length - 1; i >= 0; i--) {
            const id = containerChildren.get(i);
            if (typeof id !== "string" || !keepBlockIds.has(id)) {
              containerChildren.delete(i, 1);
            }
          }
        }
      }

      // Remove unkept surface elements and prune any dangling/top-level-frame
      // child references left behind on kept groups and kept frames.
      if (elementsMap) {
        const elementIdsToDelete: string[] = [];
        elementsMap.forEach((_el, id) => {
          if (!keepElementIds.has(id)) {
            elementIdsToDelete.push(id);
          }
        });
        for (const id of elementIdsToDelete) {
          elementsMap.delete(id);
        }
        elementsMap.forEach((el) => {
          if (el.get("type") !== "group") return;
          const groupChildren = el.get("children");
          if (!(groupChildren instanceof YMap)) return;
          const staleGroupChildren: string[] = [];
          groupChildren.forEach((_included, nestedId) => {
            if (
              topLevelFrameIds.has(nestedId) ||
              (!keepElementIds.has(nestedId) && !keepBlockIds.has(nestedId))
            ) {
              staleGroupChildren.push(nestedId);
            }
          });
          for (const nestedId of staleGroupChildren) {
            groupChildren.delete(nestedId);
          }
        });
      }
      for (const frameId of keepFrameIds) {
        const frameBlock = blocks.get(frameId);
        const childMap = frameBlock?.get("prop:childElementIds");
        if (!(childMap instanceof YMap)) continue;
        const staleFrameChildren: string[] = [];
        childMap.forEach((_included, childId) => {
          if (
            topLevelFrameIds.has(childId) ||
            (!keepElementIds.has(childId) && !keepBlockIds.has(childId))
          ) {
            staleFrameChildren.push(childId);
          }
        });
        for (const childId of staleFrameChildren) {
          childMap.delete(childId);
        }
      }

      // Reposition kept frames starting at (0, 0), assign sequential
      // presentationIndex, and synchronize slide-number placeholders.
      let nextX = 0;
      const totalSlides = keepFrameIds.length;
      for (let idx = 0; idx < keepFrameIds.length; idx++) {
        const frameId = keepFrameIds[idx];
        const frameBlock = blocks.get(frameId);
        if (!frameBlock || !keepFrameSet.has(frameId)) continue;

        frameBlock.set(
          "prop:presentationIndex",
          sequentialPresentationIndex(idx),
        );
        const frameRect = parseXywh(frameBlock.get("prop:xywh"));
        const width = frameRect
          ? frameRect[2]
          : payload.presentation.slideSize.width;
        const height = frameRect
          ? frameRect[3]
          : payload.presentation.slideSize.height;
        const dx = frameRect ? nextX - frameRect[0] : 0;
        const dy = frameRect ? 0 - frameRect[1] : 0;
        frameBlock.set("prop:xywh", formatXywh(nextX, 0, width, height));
        nextX += width + FRAME_HORIZONTAL_GAP;

        const childIds = frameChildrenByFrame.get(frameId) ?? [];
        for (const childId of childIds) {
          const childBlock = blocks.get(childId);
          if (childBlock) {
            const rect = parseXywh(childBlock.get("prop:xywh"));
            if (rect && (dx !== 0 || dy !== 0)) {
              childBlock.set(
                "prop:xywh",
                formatXywh(rect[0] + dx, rect[1] + dy, rect[2], rect[3]),
              );
            }
            if (childBlock.get("prop:deckRole") === "slide-number") {
              const richChildren = childBlock.get("sys:children");
              if (richChildren instanceof YArray) {
                for (const richId of richChildren.toArray()) {
                  if (typeof richId !== "string") continue;
                  const richBlock = blocks.get(richId);
                  const richText = richBlock?.get("prop:text");
                  if (richText instanceof YText) {
                    replaceYTextContent(
                      richText,
                      formatSlideNumberText(
                        richText.toString(),
                        idx + 1,
                        totalSlides,
                      ),
                    );
                    break;
                  }
                }
              }
            }
            continue;
          }

          const element = elementsMap?.get(childId);
          if (element) {
            const rect = parseXywh(element.get("xywh"));
            if (rect && (dx !== 0 || dy !== 0)) {
              element.set(
                "xywh",
                formatXywh(rect[0] + dx, rect[1] + dy, rect[2], rect[3]),
              );
            }
            if (element.get("type") === "connector" && (dx !== 0 || dy !== 0)) {
              const source = element.get("source");
              const target = element.get("target");
              shiftConnectorEndpoint(source, dx, dy);
              shiftConnectorEndpoint(target, dx, dy);
              if (source && !(source instanceof YMap)) {
                element.set("source", {
                  ...(source as Record<string, unknown>),
                });
              }
              if (target && !(target instanceof YMap)) {
                element.set("target", {
                  ...(target as Record<string, unknown>),
                });
              }
              const labelRaw = element.get("labelXYWH");
              const labelArr =
                labelRaw instanceof YArray ? labelRaw.toArray() : labelRaw;
              if (
                Array.isArray(labelArr) &&
                labelArr.length === 4 &&
                labelArr.every(
                  (v): v is number =>
                    typeof v === "number" && Number.isFinite(v),
                )
              ) {
                const shifted = [
                  labelArr[0] + dx,
                  labelArr[1] + dy,
                  labelArr[2],
                  labelArr[3],
                ];
                if (labelRaw instanceof YArray) {
                  labelRaw.delete(0, labelRaw.length);
                  labelRaw.insert(0, shifted);
                } else {
                  element.set("labelXYWH", shifted);
                }
              }
            }
            if (element.get("deckRole") === "slide-number") {
              const yText = element.get("text");
              if (yText instanceof YText) {
                replaceYTextContent(
                  yText,
                  formatSlideNumberText(yText.toString(), idx + 1, totalSlides),
                );
              }
            }
          }
        }
      }
    });

    const assets = payload.assets.map((asset) => {
      const bytes = decodeBase64ToBytes(asset.dataBase64);
      const buffer = bytes.buffer.slice(
        bytes.byteOffset,
        bytes.byteOffset + bytes.byteLength,
      ) as ArrayBuffer;
      return {
        key: asset.key,
        blob: new Blob([buffer], { type: asset.mime || "image/webp" }),
      };
    });

    return {
      update: encodeStateAsUpdate(doc),
      assets,
      slideCount: keepFrameIds.length,
    };
  } finally {
    doc.destroy();
  }
}

const VALID_DECK_ROLES = new Set<DeckRole>([
  "master-backdrop",
  "master-chrome",
  "slide-number",
]);

function readDeckRole(value: unknown): DeckRole | undefined {
  return typeof value === "string" && VALID_DECK_ROLES.has(value as DeckRole)
    ? (value as DeckRole)
    : undefined;
}

function toPlainYValue(value: unknown): unknown {
  if (value instanceof YText) return value.toString();
  if (value instanceof YArray) return value.toArray().map(toPlainYValue);
  if (value instanceof YMap) {
    const out: Record<string, unknown> = {};
    value.forEach((v, k) => {
      out[k] = toPlainYValue(v);
    });
    return out;
  }
  return value;
}

function normalizeAspectRatio(
  value: string | undefined,
): PresentationDeckMeta["aspectRatio"] {
  if (value === "16:9" || value === "4:3" || value === "custom") {
    return value;
  }
  return "16:9";
}

function normalizeTransitionType(
  value: string | undefined,
): NonNullable<PresentationDeckMeta["defaultTransition"]>["type"] | undefined {
  switch (value) {
    case "none":
    case "fade":
    case "push":
    case "wipe":
    case "zoom":
    case "pan":
    case "morph":
      return value;
    default:
      return undefined;
  }
}

function normalizeTransitionDirection(
  value: string | null | undefined,
):
  | NonNullable<PresentationDeckMeta["defaultTransition"]>["direction"]
  | undefined {
  switch (value) {
    case "left":
    case "right":
    case "up":
    case "down":
      return value;
    default:
      return undefined;
  }
}

function deckRoleOrder(role: DeckRole | undefined): number {
  switch (role) {
    case "master-backdrop":
      return 0;
    case "master-chrome":
      return 1;
    case "slide-number":
      return 3;
    default:
      return 2;
  }
}

function readDeltaOps(
  value: unknown,
): readonly Record<string, unknown>[] | undefined {
  if (!(value instanceof YText)) return undefined;
  const ops = value.toDelta();
  return Array.isArray(ops) && ops.length > 0
    ? (ops as Record<string, unknown>[])
    : undefined;
}

function readConnectorEndpointRelative(
  raw: unknown,
  fx: number,
  fy: number,
): { id?: string; position?: readonly [number, number] } {
  const plain = toPlainYValue(raw) as
    { id?: unknown; position?: unknown } | undefined;
  if (!plain || typeof plain !== "object") return {};
  const id =
    typeof plain.id === "string" && plain.id.trim().length > 0
      ? plain.id.trim()
      : undefined;
  let position: readonly [number, number] | undefined;
  if (
    Array.isArray(plain.position) &&
    plain.position.length === 2 &&
    typeof plain.position[0] === "number" &&
    typeof plain.position[1] === "number"
  ) {
    position = id
      ? [plain.position[0], plain.position[1]]
      : [plain.position[0] - fx, plain.position[1] - fy];
  }
  return { ...(id ? { id } : {}), ...(position ? { position } : {}) };
}

/**
 * Decodes a server-delivered `PresentationLayoutsPayload` into pure Virgultum
 * layout snapshots and normalized `PresentationDeckMeta` for Layout Picker
 * insertion, atomic Design Switch, and AI SlideDeckBuilder coupling.
 */
export function extractPresentationTemplateApplyPayload(
  payload: PresentationLayoutsPayload,
  descriptor: Pick<
    WorkspacePresentationTemplateDescriptor,
    "slug" | "version" | "title"
  >,
): {
  applyPayload: PresentationTemplateApplyPayload;
  assets: Array<{ key: string; blob: Blob }>;
} {
  const doc = new YDoc();
  try {
    applyUpdate(doc, decodeBase64ToBytes(payload.yjsUpdateBase64));
    const blocks = doc.getMap<YMap<unknown>>("blocks");
    let surfaceBlock: YMap<unknown> | null = null;
    const rawFrames: Array<{
      id: string;
      block: YMap<unknown>;
      presentationIndex: string;
      order: number;
    }> = [];

    let orderCounter = 0;
    const allRawFrames: typeof rawFrames = [];
    blocks.forEach((block, id) => {
      const flavour = block.get("sys:flavour");
      if (flavour === "myoxus:surface") {
        surfaceBlock = block;
      } else if (flavour === "myoxus:frame") {
        const presIdx = block.get("prop:presentationIndex");
        allRawFrames.push({
          id,
          block,
          presentationIndex:
            typeof presIdx === "string" && presIdx.length > 0
              ? presIdx
              : `z${String(orderCounter).padStart(4, "0")}`,
          order: orderCounter++,
        });
      }
    });

    const surface = surfaceBlock as YMap<unknown> | null;
    const boxedElements = surface?.get("prop:elements") as
      YMap<unknown> | undefined;
    const elementsMap = boxedElements?.get("value") as
      YMap<YMap<unknown>> | undefined;

    const nestedFrameIds = collectNestedFrameIds(blocks, elementsMap);
    for (const candidate of allRawFrames) {
      if (!nestedFrameIds.has(candidate.id)) {
        rawFrames.push(candidate);
      }
    }
    if (rawFrames.length === 0 && allRawFrames.length > 0) {
      rawFrames.push(...allRawFrames);
    }

    rawFrames.sort(
      (a, b) =>
        (a.presentationIndex < b.presentationIndex
          ? -1
          : a.presentationIndex > b.presentationIndex
            ? 1
            : 0) || a.order - b.order,
    );
    const manifestLayoutById = new Map(
      payload.presentation.layouts.map((item) => [item.id.toLowerCase(), item]),
    );

    const extractRichChild = (
      richId: string,
      visitedRich: Set<string>,
    ): PresentationLayoutRichChildSnapshot | null => {
      if (visitedRich.has(richId)) return null;
      visitedRich.add(richId);
      const richBlock = blocks.get(richId);
      if (!richBlock) return null;
      const richFlavour = richBlock.get("sys:flavour");
      if (typeof richFlavour !== "string") return null;

      const richProps: Record<string, unknown> = {};
      let richText: string | undefined;
      let richDelta: readonly Record<string, unknown>[] | undefined;
      const tableCellDeltas: Record<
        string,
        readonly Record<string, unknown>[]
      > = {};

      richBlock.forEach((value, key) => {
        if (!key.startsWith("prop:")) return;
        const propName = key.slice(5);
        if (propName === "text") {
          richText =
            value instanceof YText
              ? value.toString()
              : typeof value === "string"
                ? value
                : "";
          richDelta = readDeltaOps(value);
          return;
        }
        if (
          richFlavour === "myoxus:table" &&
          /^cells\.[^.]+\.text$/.test(propName)
        ) {
          const cellKey = propName.slice("cells.".length, -".text".length);
          const delta = readDeltaOps(value);
          if (delta) {
            tableCellDeltas[cellKey] = delta;
          }
        }
        richProps[propName] = toPlainYValue(value);
      });

      const nestedChildren: PresentationLayoutRichChildSnapshot[] = [];
      const sysChildren = richBlock.get("sys:children");
      if (sysChildren instanceof YArray) {
        for (const nestedId of sysChildren.toArray()) {
          if (typeof nestedId !== "string") continue;
          const nested = extractRichChild(nestedId, visitedRich);
          if (nested) nestedChildren.push(nested);
        }
      }

      return {
        flavour: richFlavour,
        props: richProps,
        ...(richText !== undefined ? { text: richText } : {}),
        ...(richDelta ? { delta: richDelta } : {}),
        ...(nestedChildren.length > 0 ? { children: nestedChildren } : {}),
        ...(Object.keys(tableCellDeltas).length > 0 ? { tableCellDeltas } : {}),
      };
    };

    const topLevelFrameIds = new Set(rawFrames.map((f) => f.id));
    const layouts: PresentationLayoutSnapshot[] = [];
    for (let idx = 0; idx < rawFrames.length; idx++) {
      const { id: frameId, block: frameBlock } = rawFrames[idx];
      const slideLayoutRaw = frameBlock.get("prop:slideLayout");
      const layoutId =
        typeof slideLayoutRaw === "string" && slideLayoutRaw.trim().length > 0
          ? slideLayoutRaw.trim()
          : (payload.presentation.layouts[idx]?.id ?? frameId);
      const manifestLayout = manifestLayoutById.get(layoutId.toLowerCase());
      const frameRect = parseXywh(frameBlock.get("prop:xywh")) ?? [
        0,
        0,
        payload.presentation.slideSize.width,
        payload.presentation.slideSize.height,
      ];
      const [fx, fy, fw, fh] = frameRect;
      const backgroundRaw = frameBlock.get("prop:background");
      const titleProp = frameBlock.get("prop:title");
      const titleStr =
        manifestLayout?.title ??
        (titleProp instanceof YText
          ? titleProp.toString()
          : typeof titleProp === "string"
            ? titleProp
            : layoutId);

      const indexedElements: Array<{
        snapshot: PresentationLayoutElementSnapshot;
        indexKey: string | undefined;
        order: number;
      }> = [];
      const visitedElementIds = new Set<string>(topLevelFrameIds);
      let seqOrder = 0;

      const extractMember = (childId: string): void => {
        if (visitedElementIds.has(childId)) return;
        visitedElementIds.add(childId);

        const childBlock = blocks.get(childId);
        if (childBlock) {
          const flavour = childBlock.get("sys:flavour");
          if (typeof flavour !== "string") return;
          const rect = parseXywh(childBlock.get("prop:xywh"));
          if (!rect) return;
          const indexRaw = childBlock.get("prop:index");
          const indexKey =
            typeof indexRaw === "string" && indexRaw.length > 0
              ? indexRaw
              : undefined;
          const props: Record<string, unknown> = {};
          childBlock.forEach((value, key) => {
            if (!key.startsWith("prop:")) return;
            const propName = key.slice(5);
            if (
              propName === "xywh" ||
              propName === "index" ||
              propName === "deckRole" ||
              propName === "morphKey"
            ) {
              return;
            }
            props[propName] = toPlainYValue(value);
          });

          const richChildren: PresentationLayoutRichChildSnapshot[] = [];
          const sysChildren = childBlock.get("sys:children");
          if (sysChildren instanceof YArray) {
            const visitedRich = new Set<string>();
            for (const richId of sysChildren.toArray()) {
              if (typeof richId !== "string") continue;
              const extracted = extractRichChild(richId, visitedRich);
              if (extracted) richChildren.push(extracted);
            }
          }

          indexedElements.push({
            indexKey,
            order: seqOrder++,
            snapshot: {
              id: childId,
              kind: "block",
              type: flavour,
              relativeRect: [rect[0] - fx, rect[1] - fy, rect[2], rect[3]],
              ...(indexKey ? { index: indexKey } : {}),
              deckRole: readDeckRole(childBlock.get("prop:deckRole")),
              morphKey:
                typeof childBlock.get("prop:morphKey") === "string"
                  ? (childBlock.get("prop:morphKey") as string)
                  : undefined,
              props,
              ...(richChildren.length > 0 ? { richChildren } : {}),
            },
          });
          // Preserve canvas elements owned exclusively by nested container blocks
          // (such as nested `myoxus:frame` or `myoxus:mermaid` blocks) on this layout.
          const nestedChildMap = childBlock.get("prop:childElementIds");
          if (nestedChildMap instanceof YMap) {
            nestedChildMap.forEach((included, nestedId) => {
              if (included) {
                extractMember(nestedId);
              }
            });
          }
          return;
        }

        const surfaceEl = elementsMap?.get(childId);
        if (!surfaceEl) return;
        const elType = surfaceEl.get("type");
        if (typeof elType !== "string") return;

        const indexRaw = surfaceEl.get("index");
        const indexKey =
          typeof indexRaw === "string" && indexRaw.length > 0
            ? indexRaw
            : undefined;

        if (elType === "group") {
          const groupChildIds: string[] = [];
          const groupChildren = surfaceEl.get("children");
          if (groupChildren instanceof YMap) {
            groupChildren.forEach((included, nestedId) => {
              if (!included || topLevelFrameIds.has(nestedId)) return;
              groupChildIds.push(nestedId);
              extractMember(nestedId);
            });
          }
          if (groupChildIds.length === 0) return;
          const props: Record<string, unknown> = {};
          surfaceEl.forEach((value, key) => {
            if (
              key === "id" ||
              key === "type" ||
              key === "xywh" ||
              key === "index" ||
              key === "deckRole" ||
              key === "morphKey" ||
              key === "children"
            ) {
              return;
            }
            props[key] = toPlainYValue(value);
          });
          indexedElements.push({
            indexKey,
            order: seqOrder++,
            snapshot: {
              id: childId,
              kind: "surface-element",
              type: "group",
              relativeRect: [0, 0, 0, 0],
              ...(indexKey ? { index: indexKey } : {}),
              deckRole: readDeckRole(surfaceEl.get("deckRole")),
              morphKey:
                typeof surfaceEl.get("morphKey") === "string"
                  ? (surfaceEl.get("morphKey") as string)
                  : undefined,
              props,
              groupChildIds,
            },
          });
          return;
        }

        const rect = parseXywh(surfaceEl.get("xywh"));
        if (!rect && elType !== "connector") return;
        const props: Record<string, unknown> = {};
        let textValue: string | undefined;
        let deltaValue: readonly Record<string, unknown>[] | undefined;
        surfaceEl.forEach((value, key) => {
          if (
            key === "id" ||
            key === "type" ||
            key === "xywh" ||
            key === "index" ||
            key === "deckRole" ||
            key === "morphKey"
          ) {
            return;
          }
          if (key === "text") {
            textValue =
              value instanceof YText
                ? value.toString()
                : typeof value === "string"
                  ? value
                  : "";
            deltaValue = readDeltaOps(value);
            return;
          }
          props[key] = toPlainYValue(value);
        });

        let connectorEndpoints:
          PresentationLayoutElementSnapshot["connectorEndpoints"] | undefined;
        if (elType === "connector") {
          const src = readConnectorEndpointRelative(
            surfaceEl.get("source"),
            fx,
            fy,
          );
          const tgt = readConnectorEndpointRelative(
            surfaceEl.get("target"),
            fx,
            fy,
          );
          delete props.source;
          delete props.target;
          delete props.labelXYWH;
          connectorEndpoints = {
            ...(src.id ? { sourceId: src.id } : {}),
            ...(src.position ? { sourcePosition: src.position } : {}),
            ...(tgt.id ? { targetId: tgt.id } : {}),
            ...(tgt.position ? { targetPosition: tgt.position } : {}),
          };
        }

        const safeRect = rect ?? [fx, fy, 0, 0];
        indexedElements.push({
          indexKey,
          order: seqOrder++,
          snapshot: {
            id: childId,
            kind: "surface-element",
            type: elType,
            relativeRect: [
              safeRect[0] - fx,
              safeRect[1] - fy,
              safeRect[2],
              safeRect[3],
            ],
            ...(indexKey ? { index: indexKey } : {}),
            deckRole: readDeckRole(surfaceEl.get("deckRole")),
            morphKey:
              typeof surfaceEl.get("morphKey") === "string"
                ? (surfaceEl.get("morphKey") as string)
                : undefined,
            props,
            ...(textValue !== undefined ? { text: textValue } : {}),
            ...(deltaValue ? { delta: deltaValue } : {}),
            ...(connectorEndpoints ? { connectorEndpoints } : {}),
          },
        });
      };

      const childMap = frameBlock.get("prop:childElementIds");
      if (childMap instanceof YMap) {
        childMap.forEach((included, childId) => {
          if (!included) return;
          extractMember(childId);
        });
      }

      // Preserve canonical paint z-order from original fractional `index` keys
      // (with semantic `deckRole` priority tiebreaker) so opaque master-chrome
      // shapes never render above text placeholders.
      indexedElements.sort((a, b) => {
        if (a.indexKey && b.indexKey && a.indexKey !== b.indexKey) {
          return a.indexKey < b.indexKey ? -1 : 1;
        }
        const roleDiff =
          deckRoleOrder(a.snapshot.deckRole) -
          deckRoleOrder(b.snapshot.deckRole);
        if (roleDiff !== 0) return roleDiff;
        return a.order - b.order;
      });

      layouts.push({
        id: layoutId,
        role: manifestLayout?.role ?? "custom",
        title: titleStr,
        width: fw,
        height: fh,
        ...(typeof backgroundRaw === "string" && backgroundRaw.length > 0
          ? { background: backgroundRaw }
          : {}),
        elements: indexedElements.map((entry) => entry.snapshot),
      });
    }

    const deckMeta = buildPresentationDeckMeta(payload, descriptor);

    const assets = payload.assets.map((asset) => {
      const bytes = decodeBase64ToBytes(asset.dataBase64);
      const buffer = bytes.buffer.slice(
        bytes.byteOffset,
        bytes.byteOffset + bytes.byteLength,
      ) as ArrayBuffer;
      return {
        key: asset.key,
        blob: new Blob([buffer], { type: asset.mime || "image/webp" }),
      };
    });

    return {
      applyPayload: {
        deckMeta,
        layouts,
      },
      assets,
    };
  } finally {
    doc.destroy();
  }
}
