// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { TextUtils } from "@virgultum/canvas-runtime/surface";
import type { FrameBlockModel } from "@virgultum/core/models";
import { Bound } from "@virgultum/core/primitives/gfx";
import {
  normalizeSlideTransition,
  type GfxModel,
  type SlideTransition,
  type SlideTransitionDirection,
} from "@virgultum/core/runtime/gfx";

export interface PresentationTransitionViewport {
  setViewportByBound: (
    bound: Bound,
    padding?: [number, number, number, number],
    smooth?: boolean,
    forceUpdate?: boolean,
    onSmoothComplete?: () => void,
  ) => void;
  cancelSmoothAnimation?: () => void;
  toViewCoord?: (x: number, y: number) => [number, number];
  zoom?: number;
  viewScale?: number;
}

export interface PresentationTransitionFrameResolver {
  resolveFrameContents: (
    frame: FrameBlockModel,
    options?: { recursive?: boolean; ordered?: boolean },
  ) => GfxModel[];
}

export interface PresentationTransitionRequest {
  readonly hostElement: HTMLElement | null;
  readonly viewport: PresentationTransitionViewport;
  readonly frameManager?: PresentationTransitionFrameResolver | null;
  readonly fromFrame?: FrameBlockModel | null;
  readonly toFrame: FrameBlockModel;
  readonly targetBound: Bound;
  readonly transition?: SlideTransition;
  /** Stepping direction (+1 forward, -1 backward) used as fallback direction for push/wipe. */
  readonly stepDirection?: 1 | -1;
  readonly onViewportCommitted?: () => void;
  /** Optional hook to exclude matched incoming canvas elements during Morph to prevent double-vision. */
  readonly excludeElementsTemporarily?: (
    ids: ReadonlySet<string>,
  ) => () => void;
  /** Optional theme color resolver for surface elements using structured Color objects. */
  readonly resolveColor?: (color: unknown) => string | undefined;
}

export interface MorphElementPair {
  readonly key: string;
  readonly outgoing: GfxModel;
  readonly incoming: GfxModel;
  readonly matchSource: "morphKey" | "semantic";
}

const DEFAULT_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";
const MORPH_STYLE_ID = "myoxus-presentation-transition-styles";
const MORPH_HIDDEN_ATTR = "data-morph-hidden";
const MORPH_HIDDEN_CSS = [
  `[${MORPH_HIDDEN_ATTR}="true"] { visibility: hidden !important; }`,
  `[data-morph-source-tag="myoxus-edgeless-image"] .resizable-img, [data-morph-source-tag="myoxus-edgeless-image"] .resizable-img img { width: 100%; height: 100%; }`,
  `[data-morph-source-tag="myoxus-edgeless-image"] .resizable-img { position: relative; overflow: hidden; }`,
].join("\n");

function ensureMorphStyles(doc: Document): void {
  if (!doc.head || doc.getElementById(MORPH_STYLE_ID)) return;
  const style = doc.createElement("style");
  style.id = MORPH_STYLE_ID;
  style.textContent = MORPH_HIDDEN_CSS;
  doc.head.append(style);
}

function escapeCssAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(value);
  }
  return value.replace(/["\\]/g, "\\$&");
}

function resolveColorValue(
  value: unknown,
  hostElement: HTMLElement,
  resolveColor?: (color: unknown) => string | undefined,
): string | undefined {
  if (resolveColor) {
    const resolved = resolveColor(value);
    if (typeof resolved === "string" && resolved.trim().length > 0) {
      return resolved.trim();
    }
  }
  if (typeof value === "string" && value.trim().length > 0) {
    return value.trim();
  }
  if (value && typeof value === "object") {
    const record = value as Record<string, unknown>;
    const rootDataset = hostElement.ownerDocument.documentElement?.dataset;
    const isDark =
      rootDataset?.theme === "dark" ||
      rootDataset?.mantineColorScheme === "dark";
    const preferred = isDark
      ? (record.dark ?? record.normal ?? record.light)
      : (record.light ?? record.normal ?? record.dark);
    if (typeof preferred === "string" && preferred.trim().length > 0) {
      return preferred.trim();
    }
  }
  return undefined;
}

function readUnrotatedBound(element: GfxModel): Bound {
  const rawXywh = (element as unknown as { xywh?: unknown }).xywh;
  if (typeof rawXywh === "string" && rawXywh.trim().length > 0) {
    try {
      const bound = Bound.deserialize(rawXywh);
      if (
        Number.isFinite(bound.x) &&
        Number.isFinite(bound.y) &&
        Number.isFinite(bound.w) &&
        Number.isFinite(bound.h) &&
        (bound.w > 0 || bound.h > 0)
      ) {
        return bound;
      }
    } catch {
      // Fall back to elementBound below when xywh is malformed.
    }
  }
  return element.elementBound;
}

function readOptionalStringProp(
  element: GfxModel,
  key: "morphKey" | "deckRole",
): string | undefined {
  const direct = (element as unknown as Record<string, unknown>)[key];
  if (typeof direct === "string" && direct.trim().length > 0) {
    return direct.trim();
  }
  const props = (element as unknown as { props?: Record<string, unknown> })
    .props;
  const fromProps = props?.[key];
  if (typeof fromProps === "string" && fromProps.trim().length > 0) {
    return fromProps.trim();
  }
  const yMap = (
    element as unknown as { yMap?: { get?: (k: string) => unknown } }
  ).yMap;
  const fromYMap = yMap?.get?.(key);
  if (typeof fromYMap === "string" && fromYMap.trim().length > 0) {
    return fromYMap.trim();
  }
  return undefined;
}

function readElementOpacity(element: GfxModel): number {
  const direct = (element as unknown as { opacity?: unknown }).opacity;
  if (typeof direct === "number" && Number.isFinite(direct)) {
    return Math.min(1, Math.max(0, direct));
  }
  const propsOpacity = (element as unknown as { props?: { opacity?: unknown } })
    .props?.opacity;
  if (typeof propsOpacity === "number" && Number.isFinite(propsOpacity)) {
    return Math.min(1, Math.max(0, propsOpacity));
  }
  return 1;
}

function readElementRotate(element: GfxModel): number {
  const direct = (element as unknown as { rotate?: unknown }).rotate;
  if (typeof direct === "number" && Number.isFinite(direct)) {
    return direct;
  }
  const propsRotate = (element as unknown as { props?: { rotate?: unknown } })
    .props?.rotate;
  if (typeof propsRotate === "number" && Number.isFinite(propsRotate)) {
    return propsRotate;
  }
  return 0;
}

function readElementSemanticBucket(element: GfxModel): string | null {
  const deckRole = readOptionalStringProp(element, "deckRole");
  if (deckRole) {
    return `role:${deckRole}`;
  }
  const flavour = (element as unknown as { flavour?: unknown }).flavour;
  if (flavour === "myoxus:edgeless-text") {
    return "kind:edgeless-text";
  }
  const type = (element as unknown as { type?: unknown }).type;
  if (type === "text") {
    return "kind:text";
  }
  return null;
}

const NON_PROXYABLE_CANVAS_TYPES = new Set([
  "connector",
  "brush",
  "highlighter",
  "group",
]);

function isMorphProxyableElement(element: GfxModel): boolean {
  const flavour = (element as unknown as { flavour?: unknown }).flavour;
  if (typeof flavour === "string" && flavour.length > 0) {
    return true;
  }
  const type = (element as unknown as { type?: unknown }).type;
  return typeof type !== "string" || !NON_PROXYABLE_CANVAS_TYPES.has(type);
}

/**
 * Resolves 1-to-1 morph element pairs between outgoing slide A and incoming
 * slide B.
 *
 * Priority 1: explicit `morphKey` matching (`outgoing.morphKey ?? outgoing.id === incoming.morphKey`
 * or `outgoing.morphKey === incoming.morphKey`).
 * Priority 2: unambiguous semantic fallback (unique matching `deckRole` or single
 * unmatched title/text element on both slides).
 */
export function resolveMorphPairs(
  outgoing: readonly GfxModel[],
  incoming: readonly GfxModel[],
): MorphElementPair[] {
  const proxyableOutgoing = outgoing.filter(isMorphProxyableElement);
  const proxyableIncoming = incoming.filter(isMorphProxyableElement);
  const pairs: MorphElementPair[] = [];
  const usedOutgoing = new Set<string>();
  const usedIncoming = new Set<string>();

  // Index incoming elements by explicit morphKey for deterministic matching.
  const incomingByMorphKey = new Map<string, GfxModel[]>();
  for (const inc of proxyableIncoming) {
    const incKey = readOptionalStringProp(inc, "morphKey");
    if (!incKey) continue;
    const list = incomingByMorphKey.get(incKey);
    if (list) list.push(inc);
    else incomingByMorphKey.set(incKey, [inc]);
  }

  for (const out of proxyableOutgoing) {
    const outMorph = readOptionalStringProp(out, "morphKey");
    const candidateKeys = outMorph ? [outMorph, out.id] : [out.id];
    let matched: GfxModel | undefined;
    let matchedKey = "";

    for (const key of candidateKeys) {
      const list = incomingByMorphKey.get(key);
      const next = list?.find((candidate) => !usedIncoming.has(candidate.id));
      if (next) {
        matched = next;
        matchedKey = key;
        break;
      }
    }

    // Also handle reverse duplication (incoming is original whose id equals outgoing.morphKey).
    if (!matched && outMorph) {
      const reverse = proxyableIncoming.find(
        (candidate) =>
          !usedIncoming.has(candidate.id) && candidate.id === outMorph,
      );
      if (reverse) {
        matched = reverse;
        matchedKey = outMorph;
      }
    }

    if (matched) {
      usedOutgoing.add(out.id);
      usedIncoming.add(matched.id);
      pairs.push({
        key: matchedKey,
        outgoing: out,
        incoming: matched,
        matchSource: "morphKey",
      });
    }
  }

  // Unambiguous semantic fallback for remaining unmatched elements.
  const outBuckets = new Map<string, GfxModel[]>();
  for (const out of proxyableOutgoing) {
    if (usedOutgoing.has(out.id)) continue;
    const bucket = readElementSemanticBucket(out);
    if (!bucket) continue;
    const list = outBuckets.get(bucket);
    if (list) list.push(out);
    else outBuckets.set(bucket, [out]);
  }
  const incBuckets = new Map<string, GfxModel[]>();
  for (const inc of proxyableIncoming) {
    if (usedIncoming.has(inc.id)) continue;
    const bucket = readElementSemanticBucket(inc);
    if (!bucket) continue;
    const list = incBuckets.get(bucket);
    if (list) list.push(inc);
    else incBuckets.set(bucket, [inc]);
  }

  for (const [bucket, outList] of outBuckets) {
    const incList = incBuckets.get(bucket);
    if (outList.length === 1 && incList?.length === 1) {
      const out = outList[0];
      const inc = incList[0];
      usedOutgoing.add(out.id);
      usedIncoming.add(inc.id);
      pairs.push({
        key: bucket,
        outgoing: out,
        incoming: inc,
        matchSource: "semantic",
      });
    }
  }

  return pairs;
}

function resolveDirection(
  transition: SlideTransition,
  stepDirection: 1 | -1 = 1,
): SlideTransitionDirection {
  if (transition.direction) return transition.direction;
  return stepDirection === -1 ? "right" : "left";
}

function captureOutgoingLayer(hostElement: HTMLElement): HTMLElement {
  const doc = hostElement.ownerDocument;
  const overlay = doc.createElement("div");
  overlay.dataset.presentationTransitionOverlay = "true";
  overlay.setAttribute("aria-hidden", "true");
  Object.assign(overlay.style, {
    position: "absolute",
    inset: "0",
    pointerEvents: "none",
    overflow: "hidden",
    zIndex: "100",
    willChange: "transform, opacity, clip-path",
  });

  const computedBg =
    doc.defaultView?.getComputedStyle?.(hostElement)?.backgroundColor;
  overlay.style.backgroundColor =
    computedBg && computedBg !== "rgba(0, 0, 0, 0)"
      ? computedBg
      : "var(--myoxus-background-primary-color, transparent)";

  const canvases = Array.from(hostElement.querySelectorAll("canvas")).filter(
    (canvas) => canvas.width > 0 && canvas.height > 0,
  );
  if (canvases.length > 0 && typeof doc.createElement === "function") {
    try {
      const hostRect = hostElement.getBoundingClientRect();
      const dpr = Math.max(1, doc.defaultView?.devicePixelRatio ?? 1);
      const useHostSize = hostRect.width > 0 && hostRect.height > 0;
      const snapshotCanvas = doc.createElement("canvas");
      snapshotCanvas.width = useHostSize
        ? Math.max(1, Math.round(hostRect.width * dpr))
        : canvases[0].width;
      snapshotCanvas.height = useHostSize
        ? Math.max(1, Math.round(hostRect.height * dpr))
        : canvases[0].height;
      Object.assign(snapshotCanvas.style, {
        width: "100%",
        height: "100%",
        display: "block",
      });
      const ctx = snapshotCanvas.getContext("2d");
      if (ctx) {
        const sortedCanvases = canvases
          .map((canvas, order) => {
            const rawZ = doc.defaultView?.getComputedStyle?.(canvas)?.zIndex;
            const parsedZ = rawZ && rawZ !== "auto" ? Number(rawZ) : 0;
            return {
              canvas,
              order,
              zIndex: Number.isFinite(parsedZ) ? parsedZ : 0,
            };
          })
          .sort((a, b) => a.zIndex - b.zIndex || a.order - b.order);

        for (const { canvas } of sortedCanvases) {
          const canvasRect = canvas.getBoundingClientRect();
          if (useHostSize && canvasRect.width > 0 && canvasRect.height > 0) {
            ctx.drawImage(
              canvas,
              (canvasRect.left - hostRect.left) * dpr,
              (canvasRect.top - hostRect.top) * dpr,
              canvasRect.width * dpr,
              canvasRect.height * dpr,
            );
          } else {
            ctx.drawImage(
              canvas,
              0,
              0,
              snapshotCanvas.width,
              snapshotCanvas.height,
            );
          }
        }
        overlay.append(snapshotCanvas);
      }
    } catch {
      // Cross-origin or headless canvas environments fall back cleanly to backdrop color.
    }
  }

  return overlay;
}

interface ScreenRect {
  left: number;
  top: number;
  width: number;
  height: number;
  modelWidth: number;
  modelHeight: number;
}

function projectElementToScreen(
  element: GfxModel,
  viewport: PresentationTransitionViewport,
  hostElement: HTMLElement,
): ScreenRect {
  const bound = readUnrotatedBound(element);
  const zoom =
    typeof viewport.zoom === "number" && Number.isFinite(viewport.zoom)
      ? viewport.zoom
      : 1;
  const viewScale =
    typeof viewport.viewScale === "number" &&
    Number.isFinite(viewport.viewScale)
      ? viewport.viewScale
      : 1;
  if (typeof viewport.toViewCoord === "function") {
    const [left, top] = viewport.toViewCoord(bound.x, bound.y);
    const [right, bottom] = viewport.toViewCoord(
      bound.x + bound.w,
      bound.y + bound.h,
    );
    const spanW = right - left;
    const spanH = bottom - top;
    return {
      left,
      top,
      width: Math.max(1, spanW > 0 ? spanW : bound.w * zoom * viewScale),
      height: Math.max(1, spanH > 0 ? spanH : bound.h * zoom * viewScale),
      modelWidth: bound.w,
      modelHeight: bound.h,
    };
  }
  const domNode = hostElement.querySelector<HTMLElement>(
    `[data-block-id="${escapeCssAttr(element.id)}"]`,
  );
  if (domNode) {
    const hostRect = hostElement.getBoundingClientRect();
    const nodeRect = domNode.getBoundingClientRect();
    return {
      left: nodeRect.left - hostRect.left,
      top: nodeRect.top - hostRect.top,
      width: Math.max(1, nodeRect.width),
      height: Math.max(1, nodeRect.height),
      modelWidth: bound.w,
      modelHeight: bound.h,
    };
  }
  return {
    left: bound.x,
    top: bound.y,
    width: Math.max(1, bound.w),
    height: Math.max(1, bound.h),
    modelWidth: bound.w,
    modelHeight: bound.h,
  };
}

const MORPH_SKIP_TAGS = new Set([
  "script",
  "style",
  "slot",
  "myoxus-block-selection",
  "edgeless-note-mask",
  "block-selection",
  "edgeless-frame-title",
  "myoxus-block-handle",
]);

const MORPH_STRIP_ATTRS = new Set([
  "id",
  "data-block-id",
  "data-morph-hidden",
  "contenteditable",
]);

const MORPH_COPY_COMPUTED_PROPS = [
  "display",
  "boxSizing",
  "color",
  "fontFamily",
  "fontSize",
  "fontWeight",
  "fontStyle",
  "lineHeight",
  "textAlign",
  "backgroundColor",
  "borderRadius",
] as const;

const MORPH_ROTATED_INNER_CLASSES = [
  "edgeless-text-block-container",
  "myoxus-image-container",
] as const;

function stripRotateTransform(transform: string): string {
  const cleaned = transform
    .replace(/\brotate(?:[XYZ]|3d)?\([^)]*\)/gi, "")
    .trim();
  return cleaned.length > 0 ? cleaned : "none";
}

/**
 * Clones a live DOM subtree into purely inert HTML/SVG nodes so appending the
 * morph proxy never triggers custom-element `connectedCallback()` lifecycles
 * (which assume live Virgultum model/host properties).
 */
function cloneAsInertDom(
  node: Node,
  doc: Document,
  isRoot = false,
): Node | null {
  if (node.nodeType === Node.TEXT_NODE) {
    return doc.createTextNode(node.textContent ?? "");
  }
  if (node.nodeType !== Node.ELEMENT_NODE) {
    return null;
  }

  const el = node as Element;
  const tag = el.localName.toLowerCase();
  if (MORPH_SKIP_TAGS.has(tag)) {
    return null;
  }
  if (tag === "block-caption-editor" && !el.textContent?.trim()) {
    return null;
  }

  const isCustomElement = tag.includes("-");
  const out = isCustomElement
    ? doc.createElement("div")
    : el.namespaceURI === "http://www.w3.org/2000/svg"
      ? doc.createElementNS("http://www.w3.org/2000/svg", el.localName)
      : doc.createElement(el.localName);

  for (const attr of Array.from(el.attributes)) {
    const lowerName = attr.name.toLowerCase();
    if (MORPH_STRIP_ATTRS.has(lowerName) || lowerName.startsWith("on")) {
      continue;
    }
    try {
      out.setAttribute(attr.name, attr.value);
    } catch {
      // Ignore invalid attribute names on exotic nodes.
    }
  }

  if (isCustomElement) {
    out.setAttribute("data-morph-source-tag", tag);
    const view = doc.defaultView;
    if (
      !isRoot &&
      view &&
      typeof view.getComputedStyle === "function" &&
      el instanceof view.HTMLElement &&
      el.isConnected &&
      out instanceof view.HTMLElement
    ) {
      try {
        const computed = view.getComputedStyle(el);
        for (const prop of MORPH_COPY_COMPUTED_PROPS) {
          if (!out.style[prop]) {
            const val = computed[prop];
            if (val) {
              out.style[prop] = val;
            }
          }
        }
      } catch {
        // Ignore detached or jsdom computed style lookup failures.
      }
    }
  }

  out.classList?.remove("block-idle");

  if (out instanceof HTMLElement) {
    if (out.style.visibility === "hidden") {
      out.style.visibility = "visible";
    }
    if (
      MORPH_ROTATED_INNER_CLASSES.some((cls) => out.classList.contains(cls)) &&
      out.style.transform
    ) {
      out.style.transform = stripRotateTransform(out.style.transform);
    }
  }

  if (
    typeof HTMLCanvasElement !== "undefined" &&
    el instanceof HTMLCanvasElement &&
    out instanceof HTMLCanvasElement
  ) {
    out.width = el.width;
    out.height = el.height;
    try {
      out.getContext("2d")?.drawImage(el, 0, 0);
    } catch {
      // Ignore tainted canvas sources.
    }
  }

  const children =
    el.childNodes.length > 0
      ? el.childNodes
      : el.shadowRoot
        ? el.shadowRoot.childNodes
        : el.childNodes;
  for (const child of Array.from(children)) {
    const clonedChild = cloneAsInertDom(child, doc, false);
    if (clonedChild) {
      out.append(clonedChild);
    }
  }

  return out;
}

function readBlockModelScale(element: GfxModel): number {
  const flavour = (element as { flavour?: unknown }).flavour;
  if (flavour !== "myoxus:edgeless-text") return 1;
  const rawScale = (element as { props?: { scale?: unknown } }).props?.scale;
  return typeof rawScale === "number" &&
    Number.isFinite(rawScale) &&
    rawScale > 0
    ? rawScale
    : 1;
}

function readNoteInnerScale(element: GfxModel): number {
  const flavour = (element as { flavour?: unknown }).flavour;
  if (flavour !== "myoxus:note") return 1;
  const rawScale = (element as { props?: { edgeless?: { scale?: unknown } } })
    .props?.edgeless?.scale;
  return typeof rawScale === "number" &&
    Number.isFinite(rawScale) &&
    rawScale > 0
    ? rawScale
    : 1;
}

function parsePositivePx(raw: string | undefined): number | null {
  if (!raw) return null;
  const match = /^([0-9]+(?:\.[0-9]+)?)px$/i.exec(raw.trim());
  if (!match) return null;
  const value = Number(match[1]);
  return Number.isFinite(value) && value > 0 ? value : null;
}

function createMorphProxyElement(
  doc: Document,
  hostElement: HTMLElement,
  pair: MorphElementPair,
  fromRect: ScreenRect,
  resolveColor?: (color: unknown) => string | undefined,
): HTMLElement {
  const proxy = doc.createElement("div");
  proxy.dataset.morphProxy = pair.key;
  proxy.setAttribute("aria-hidden", "true");
  Object.assign(proxy.style, {
    position: "absolute",
    left: "0",
    top: "0",
    width: `${fromRect.width}px`,
    height: `${fromRect.height}px`,
    transformOrigin: "center center",
    pointerEvents: "none",
    willChange: "transform, opacity",
    boxSizing: "border-box",
    overflow: "hidden",
  });

  // Prefer cloning a live DOM block representation into an inert subtree if
  // mounted (edgeless-text, image, note).
  const sourceDom = hostElement.querySelector<HTMLElement>(
    `[data-block-id="${escapeCssAttr(pair.outgoing.id)}"]`,
  );
  if (sourceDom) {
    const clone = cloneAsInertDom(sourceDom, doc, true) as HTMLElement | null;
    if (clone) {
      const canScaleFromModel =
        fromRect.modelWidth > 0 && fromRect.modelHeight > 0;
      const flavour = (pair.outgoing as { flavour?: unknown }).flavour;
      if (flavour === "myoxus:edgeless-text") {
        // `myoxus-edgeless-text` applies `scale(props.scale * zoom)` on the host
        // element itself while sizing the host to pre-scale CSS dimensions.
        const blockScale = readBlockModelScale(pair.outgoing);
        Object.assign(clone.style, {
          position: "absolute",
          left: "0",
          top: "0",
          width: canScaleFromModel
            ? `${fromRect.modelWidth / blockScale}px`
            : "100%",
          height: canScaleFromModel
            ? `${fromRect.modelHeight / blockScale}px`
            : "100%",
          transformOrigin: "0 0",
          transform: canScaleFromModel
            ? `scale(${(fromRect.width / fromRect.modelWidth) * blockScale}, ${(fromRect.height / fromRect.modelHeight) * blockScale})`
            : "none",
          visibility: "visible",
          opacity: "1",
          margin: "0",
          pointerEvents: "none",
        });
      } else if (flavour === "myoxus:frame") {
        // `FrameBlockComponent` sizes itself directly to zoomed viewport pixels
        // (`bindGfx(true)`), so filling the proxy avoids double-scaling by `zoom`.
        Object.assign(clone.style, {
          position: "absolute",
          left: "0",
          top: "0",
          width: "100%",
          height: "100%",
          transformOrigin: "0 0",
          transform: "none",
          visibility: "visible",
          opacity: "1",
          margin: "0",
          pointerEvents: "none",
        });
      } else {
        // Other GFX block hosts (`myoxus:note`, `myoxus:bookmark`, embeds,
        // `myoxus:image`) apply `scale(zoom)` on the host while any model-level
        // scale lives on an inner container; preserve the pre-scale host size so
        // the inner container is not double-scaled.
        const noteInnerScale = readNoteInnerScale(pair.outgoing);
        const inlineWidthPx = parsePositivePx(sourceDom.style.width);
        const inlineHeightRaw = sourceDom.style.height?.trim().toLowerCase();
        const inlineHeightPx = parsePositivePx(sourceDom.style.height);
        const resolvedWidth = canScaleFromModel
          ? `${inlineWidthPx ?? fromRect.modelWidth / noteInnerScale}px`
          : "100%";
        const resolvedHeight = canScaleFromModel
          ? inlineHeightRaw === "unset" || inlineHeightRaw === "auto"
            ? inlineHeightRaw
            : `${inlineHeightPx ?? fromRect.modelHeight / noteInnerScale}px`
          : "100%";
        Object.assign(clone.style, {
          position: "absolute",
          left: "0",
          top: "0",
          width: resolvedWidth,
          height: resolvedHeight,
          transformOrigin: "0 0",
          transform: canScaleFromModel
            ? `scale(${fromRect.width / fromRect.modelWidth}, ${fromRect.height / fromRect.modelHeight})`
            : "none",
          visibility: "visible",
          opacity: "1",
          margin: "0",
          pointerEvents: "none",
        });
      }
      proxy.append(clone);
      return proxy;
    }
  }

  // Otherwise construct a lightweight visual proxy for surface shapes/text.
  const outgoing = pair.outgoing as unknown as {
    type?: string;
    fillColor?: unknown;
    filled?: boolean;
    strokeColor?: unknown;
    strokeWidth?: number;
    strokeStyle?: string;
    shapeType?: string;
    contour?: readonly (readonly [number, number])[];
    mermaidContour?: readonly (readonly [number, number])[];
    radius?: number;
    text?: { toString?: () => string };
    textDisplay?: boolean;
    color?: unknown;
    fontSize?: number;
    fontFamily?: string;
    fontWeight?: string;
    fontStyle?: string;
    textAlign?: string;
    textVerticalAlign?: string;
  };

  let usedSvgShape = false;
  if (outgoing.type === "shape") {
    const resolvedFill = resolveColorValue(
      outgoing.fillColor,
      hostElement,
      resolveColor,
    );
    const resolvedStroke = resolveColorValue(
      outgoing.strokeColor,
      hostElement,
      resolveColor,
    );
    const fill =
      outgoing.filled !== false && resolvedFill ? resolvedFill : "transparent";
    const stroke = resolvedStroke ?? "transparent";
    const scale =
      fromRect.modelWidth > 0 ? fromRect.width / fromRect.modelWidth : 1;
    const rawStrokeW =
      typeof outgoing.strokeWidth === "number" ? outgoing.strokeWidth : 1;
    const hasStroke = outgoing.strokeStyle !== "none" && rawStrokeW > 0;

    const rawContour =
      Array.isArray(outgoing.contour) && outgoing.contour.length >= 3
        ? outgoing.contour
        : Array.isArray(outgoing.mermaidContour) &&
            outgoing.mermaidContour.length >= 3
          ? outgoing.mermaidContour
          : outgoing.shapeType === "diamond"
            ? ([
                [0.5, 0],
                [1, 0.5],
                [0.5, 1],
                [0, 0.5],
              ] as const)
            : outgoing.shapeType === "triangle"
              ? ([
                  [0.5, 0],
                  [1, 1],
                  [0, 1],
                ] as const)
              : null;

    const validPolygon =
      rawContour?.filter(
        (pt) =>
          Array.isArray(pt) &&
          pt.length >= 2 &&
          Number.isFinite(pt[0]) &&
          Number.isFinite(pt[1]),
      ) ?? null;

    if (validPolygon && validPolygon.length >= 3) {
      usedSvgShape = true;
      // Allow outer half of polygon strokes and sharp miter tips to render
      // without being clipped by the proxy container.
      proxy.style.overflow = "visible";
      const svgNs = "http://www.w3.org/2000/svg";
      const svg = doc.createElementNS(svgNs, "svg");
      const w = Math.max(1, fromRect.width);
      const h = Math.max(1, fromRect.height);
      svg.setAttribute("viewBox", `0 0 ${w} ${h}`);
      svg.setAttribute("preserveAspectRatio", "none");
      Object.assign(svg.style, {
        position: "absolute",
        left: "0",
        top: "0",
        width: "100%",
        height: "100%",
        overflow: "visible",
      });
      const polygon = doc.createElementNS(svgNs, "polygon");
      polygon.setAttribute(
        "points",
        validPolygon.map(([nx, ny]) => `${nx * w},${ny * h}`).join(" "),
      );
      polygon.setAttribute("fill", fill);
      if (hasStroke) {
        polygon.setAttribute("stroke", stroke);
        polygon.setAttribute("stroke-width", `${rawStrokeW * scale}`);
        if (outgoing.strokeStyle === "dash") {
          polygon.setAttribute(
            "stroke-dasharray",
            `${Math.max(4, rawStrokeW * scale * 3)} ${Math.max(3, rawStrokeW * scale * 2)}`,
          );
        }
      } else {
        polygon.setAttribute("stroke", "none");
      }
      svg.append(polygon);
      proxy.append(svg);
    } else {
      proxy.style.backgroundColor = fill;
      if (!hasStroke) {
        proxy.style.border = "none";
      } else {
        const cssBorderStyle =
          outgoing.strokeStyle === "dash" ? "dashed" : "solid";
        proxy.style.border = `${rawStrokeW * scale}px ${cssBorderStyle} ${stroke}`;
      }
      if (outgoing.shapeType === "ellipse") {
        proxy.style.borderRadius = "50%";
      } else if (typeof outgoing.radius === "number" && outgoing.radius > 0) {
        const r = outgoing.radius;
        const radiusPx =
          r < 1 ? Math.min(fromRect.width * r, fromRect.height * r) : r * scale;
        proxy.style.borderRadius = `${radiusPx}px`;
      }
    }
  }

  const labelText =
    outgoing.textDisplay === false ? undefined : outgoing.text?.toString?.();
  if (labelText && labelText !== "[object Object]") {
    const isShape = outgoing.type === "shape";
    const textHost =
      usedSvgShape || isShape ? doc.createElement("span") : proxy;
    if (usedSvgShape || isShape) {
      const verticalAlign =
        outgoing.textVerticalAlign === "top"
          ? "flex-start"
          : outgoing.textVerticalAlign === "bottom"
            ? "flex-end"
            : "center";
      Object.assign(textHost.style, {
        position: "absolute",
        inset: "0",
        display: "flex",
        flexDirection: "column",
        justifyContent: verticalAlign,
        boxSizing: "border-box",
        lineHeight: "normal",
        textAlign:
          typeof outgoing.textAlign === "string" && outgoing.textAlign
            ? outgoing.textAlign
            : "center",
        pointerEvents: "none",
      });
      proxy.append(textHost);
    } else {
      proxy.style.overflow = "visible";
      textHost.style.lineHeight = "normal";
      if (typeof outgoing.textAlign === "string" && outgoing.textAlign) {
        textHost.style.textAlign = outgoing.textAlign;
      }
    }
    textHost.style.whiteSpace = "pre-wrap";
    textHost.textContent = labelText;
    const resolvedTextColor = resolveColorValue(
      outgoing.color,
      hostElement,
      resolveColor,
    );
    if (resolvedTextColor) {
      textHost.style.color = resolvedTextColor;
    }
    if (typeof outgoing.fontSize === "number") {
      const scale =
        fromRect.modelHeight > 0 ? fromRect.height / fromRect.modelHeight : 1;
      textHost.style.fontSize = `${outgoing.fontSize * scale}px`;
    }
    if (typeof outgoing.fontFamily === "string" && outgoing.fontFamily) {
      textHost.style.fontFamily = TextUtils.wrapFontFamily(outgoing.fontFamily);
    }
    if (typeof outgoing.fontWeight === "string" && outgoing.fontWeight) {
      textHost.style.fontWeight = outgoing.fontWeight;
    }
    if (typeof outgoing.fontStyle === "string" && outgoing.fontStyle) {
      textHost.style.fontStyle = outgoing.fontStyle;
    }
  }

  return proxy;
}

function pushKeyframes(direction: SlideTransitionDirection): Keyframe[] {
  switch (direction) {
    case "right":
      return [
        { transform: "translate3d(0, 0, 0)" },
        { transform: "translate3d(100%, 0, 0)" },
      ];
    case "up":
      return [
        { transform: "translate3d(0, 0, 0)" },
        { transform: "translate3d(0, -100%, 0)" },
      ];
    case "down":
      return [
        { transform: "translate3d(0, 0, 0)" },
        { transform: "translate3d(0, 100%, 0)" },
      ];
    case "left":
    default:
      return [
        { transform: "translate3d(0, 0, 0)" },
        { transform: "translate3d(-100%, 0, 0)" },
      ];
  }
}

function wipeKeyframes(direction: SlideTransitionDirection): Keyframe[] {
  switch (direction) {
    case "right":
      return [
        { clipPath: "inset(0 0 0 0)" },
        { clipPath: "inset(0 0 0 100%)" },
      ];
    case "up":
      return [
        { clipPath: "inset(0 0 0 0)" },
        { clipPath: "inset(0 0 100% 0)" },
      ];
    case "down":
      return [
        { clipPath: "inset(0 0 0 0)" },
        { clipPath: "inset(100% 0 0 0)" },
      ];
    case "left":
    default:
      return [
        { clipPath: "inset(0 0 0 0)" },
        { clipPath: "inset(0 100% 0 0)" },
      ];
  }
}

/**
 * Cancellable GPU-composited slide transition controller for Edgeless
 * Presentation mode, supporting `none`, `fade`, `push`, `wipe`, `zoom`,
 * `pan`, and live `morph` element interpolation.
 *
 * Guarantees deterministic DOM cleanup, target visibility restoration, and
 * cancellation on rapid stepping, resize, fullscreen change, or exit, and
 * degrades immediately to a direct cut under `prefers-reduced-motion: reduce`.
 */
export class PresentationTransitionController {
  private _activeCleanups: Array<() => void> = [];
  private _disposed = false;
  private _active = false;

  get active(): boolean {
    return this._active;
  }

  /** Returns whether the current environment requests reduced motion. */
  isReducedMotion(win?: Window | null): boolean {
    const targetWindow =
      win ?? (typeof window !== "undefined" ? window : undefined);
    return (
      targetWindow?.matchMedia?.("(prefers-reduced-motion: reduce)")
        ?.matches === true
    );
  }

  /** Immediately cancels any running transition animation, restores hidden targets, and removes transient overlays. */
  cancel(): void {
    const cleanups = this._activeCleanups;
    this._activeCleanups = [];
    this._active = false;
    for (const fn of cleanups) {
      try {
        fn();
      } catch {
        // Never allow cleanup errors to leave orphaned overlays or hidden target elements.
      }
    }
  }

  /** Disposes this controller and guarantees zero leaked overlays, timers, or hidden target styles. */
  dispose(): void {
    this._disposed = true;
    this.cancel();
  }

  /** Executes a slide transition onto `targetBound` using `request.transition`. */
  transitionTo(request: PresentationTransitionRequest): void {
    if (this._disposed) return;
    this.cancel();

    const effective = normalizeSlideTransition(request.transition);
    const ownerWindow =
      request.hostElement?.ownerDocument?.defaultView ??
      (typeof window !== "undefined" ? window : null);

    if (
      !effective ||
      effective.type === "none" ||
      effective.durationMs <= 0 ||
      this.isReducedMotion(ownerWindow)
    ) {
      request.viewport.setViewportByBound(
        request.targetBound,
        [0, 0, 0, 0],
        false,
      );
      if (this._disposed) return;
      request.onViewportCommitted?.();
      return;
    }

    if (effective.type === "pan") {
      this._active = true;
      let panCancelled = false;
      const panCleanup = () => {
        panCancelled = true;
        request.viewport.cancelSmoothAnimation?.();
      };
      this._activeCleanups.push(panCleanup);
      const onPanComplete = () => {
        if (!this._activeCleanups.includes(panCleanup)) return;
        this._activeCleanups = this._activeCleanups.filter(
          (fn) => fn !== panCleanup,
        );
        if (this._activeCleanups.length === 0) {
          this._active = false;
        }
      };
      try {
        request.viewport.setViewportByBound(
          request.targetBound,
          [0, 0, 0, 0],
          true,
          true,
          onPanComplete,
        );
        if (this._disposed || panCancelled) {
          // Synchronous cancellation during `setViewportByBound` (e.g. via
          // `_forceCompleteResize()` -> `sizeUpdated` -> `cancel()`) popped
          // `panCleanup` before `smoothTranslate`/`smoothZoom` started.
          request.viewport.cancelSmoothAnimation?.();
          return;
        }
        request.onViewportCommitted?.();
      } catch (error) {
        if (this._activeCleanups.includes(panCleanup)) {
          this._activeCleanups = this._activeCleanups.filter(
            (fn) => fn !== panCleanup,
          );
          panCleanup();
          if (this._activeCleanups.length === 0) {
            this._active = false;
          }
        }
        throw error;
      }
      return;
    }

    const host = request.hostElement;
    if (!host) {
      request.viewport.setViewportByBound(
        request.targetBound,
        [0, 0, 0, 0],
        false,
      );
      if (this._disposed) return;
      request.onViewportCommitted?.();
      return;
    }

    if (
      effective.type === "morph" &&
      request.fromFrame &&
      request.fromFrame.id !== request.toFrame.id &&
      request.frameManager
    ) {
      const outgoing = request.frameManager.resolveFrameContents(
        request.fromFrame,
        { recursive: true },
      );
      const incoming = request.frameManager.resolveFrameContents(
        request.toFrame,
        { recursive: true },
      );
      const pairs = resolveMorphPairs(outgoing, incoming);
      if (pairs.length > 0) {
        this._runMorphTransition(host, request, pairs, effective.durationMs);
        return;
      }
    }

    // Capture outgoing viewport layer before snapping camera to the incoming slide.
    const overlay = captureOutgoingLayer(host);
    const visualType = effective.type === "morph" ? "fade" : effective.type;
    overlay.dataset.transitionType = visualType;

    let cleaned = false;
    let animation: Animation | null = null;
    let fallbackTimer: ReturnType<typeof setTimeout> | null = null;

    const cleanup = () => {
      if (cleaned) return;
      cleaned = true;
      if (fallbackTimer !== null) {
        clearTimeout(fallbackTimer);
        fallbackTimer = null;
      }
      if (animation) {
        const anim = animation;
        animation = null;
        try {
          anim.cancel();
        } catch {
          // Ignore already-cancelled animations.
        }
      }
      overlay.remove();
      this._activeCleanups = this._activeCleanups.filter(
        (fn) => fn !== cleanup,
      );
      if (this._activeCleanups.length === 0) {
        this._active = false;
      }
    };

    this._active = true;
    this._activeCleanups.push(cleanup);

    try {
      host.append(overlay);

      request.viewport.setViewportByBound(
        request.targetBound,
        [0, 0, 0, 0],
        false,
      );
      if (cleaned || this._disposed) return;
      request.onViewportCommitted?.();
      if (cleaned || this._disposed) return;

      const direction = resolveDirection(effective, request.stepDirection ?? 1);
      let keyframes: Keyframe[];
      switch (visualType) {
        case "push":
          keyframes = pushKeyframes(direction);
          break;
        case "wipe":
          keyframes = wipeKeyframes(direction);
          break;
        case "zoom":
          keyframes = [
            { transform: "scale(1)", opacity: 1 },
            { transform: "scale(1.08)", opacity: 0 },
          ];
          break;
        case "fade":
        default:
          keyframes = [{ opacity: 1 }, { opacity: 0 }];
          break;
      }

      if (typeof overlay.animate === "function") {
        try {
          animation = overlay.animate(keyframes, {
            duration: effective.durationMs,
            easing: DEFAULT_EASING,
            fill: "forwards",
          });
          animation.onfinish = cleanup;
          animation.oncancel = cleanup;
        } catch {
          cleanup();
        }
      } else {
        fallbackTimer = setTimeout(cleanup, effective.durationMs);
      }
    } catch (error) {
      cleanup();
      throw error;
    }
  }

  private _runMorphTransition(
    host: HTMLElement,
    request: PresentationTransitionRequest,
    pairs: readonly MorphElementPair[],
    durationMs: number,
  ): void {
    const doc = host.ownerDocument;
    ensureMorphStyles(doc);

    const hiddenTargetNodes: HTMLElement[] = [];
    const animations: Animation[] = [];
    let restoreCanvasExclusions: (() => void) | null = null;
    let backdropOverlay: HTMLElement | null = null;
    let morphOverlay: HTMLElement | null = null;
    let cleaned = false;
    let fallbackTimer: ReturnType<typeof setTimeout> | null = null;

    const cleanup = () => {
      if (cleaned) return;
      cleaned = true;
      if (fallbackTimer !== null) {
        clearTimeout(fallbackTimer);
        fallbackTimer = null;
      }
      for (const anim of animations) {
        try {
          anim.cancel();
        } catch {
          // Ignore already finished/cancelled animations.
        }
      }
      for (const node of hiddenTargetNodes) {
        node.removeAttribute(MORPH_HIDDEN_ATTR);
      }
      if (restoreCanvasExclusions) {
        const restore = restoreCanvasExclusions;
        restoreCanvasExclusions = null;
        try {
          restore();
        } catch {
          // Ignore already-disposed renderers.
        }
      }
      morphOverlay?.remove();
      backdropOverlay?.remove();
      this._activeCleanups = this._activeCleanups.filter(
        (fn) => fn !== cleanup,
      );
      if (this._activeCleanups.length === 0) {
        this._active = false;
      }
    };

    this._active = true;
    this._activeCleanups.push(cleanup);

    try {
      // 1. Snapshot outgoing geometry & proxies BEFORE viewport changes.
      const snapshots = pairs.map((pair) => {
        const fromRect = projectElementToScreen(
          pair.outgoing,
          request.viewport,
          host,
        );
        const proxy = createMorphProxyElement(
          doc,
          host,
          pair,
          fromRect,
          request.resolveColor,
        );
        return {
          pair,
          fromRect,
          fromRotate: readElementRotate(pair.outgoing),
          fromOpacity: readElementOpacity(pair.outgoing),
          proxy,
        };
      });

      // Cross-fade layer for unmatched outgoing slide elements.
      backdropOverlay = captureOutgoingLayer(host);
      backdropOverlay.dataset.transitionType = "morph-backdrop";
      backdropOverlay.style.zIndex = "99";
      host.append(backdropOverlay);

      // Hide matched incoming canvas elements on the renderer before committing viewport.
      if (request.excludeElementsTemporarily) {
        const incomingIds = new Set(pairs.map((pair) => pair.incoming.id));
        restoreCanvasExclusions =
          request.excludeElementsTemporarily(incomingIds);
      }

      // 2. Switch viewport to incoming slide.
      request.viewport.setViewportByBound(
        request.targetBound,
        [0, 0, 0, 0],
        false,
      );
      if (cleaned || this._disposed) return;
      request.onViewportCommitted?.();
      if (cleaned || this._disposed) return;

      // 3. Create transient screen-space morph layer and hide real matched DOM targets
      // via a dedicated attribute so GfxViewportRendering's rAF `style.visibility`
      // management is never overwritten or restored to `"hidden"`.
      morphOverlay = doc.createElement("div");
      morphOverlay.dataset.presentationTransitionOverlay = "true";
      morphOverlay.dataset.transitionType = "morph";
      morphOverlay.setAttribute("aria-hidden", "true");
      Object.assign(morphOverlay.style, {
        position: "absolute",
        inset: "0",
        pointerEvents: "none",
        overflow: "hidden",
        zIndex: "100",
      });

      for (const snap of snapshots) {
        const targetNode = host.querySelector<HTMLElement>(
          `[data-block-id="${escapeCssAttr(snap.pair.incoming.id)}"]`,
        );
        if (targetNode) {
          targetNode.setAttribute(MORPH_HIDDEN_ATTR, "true");
          hiddenTargetNodes.push(targetNode);
        }

        const toRect = projectElementToScreen(
          snap.pair.incoming,
          request.viewport,
          host,
        );
        const toRotate = readElementRotate(snap.pair.incoming);
        const toOpacity = readElementOpacity(snap.pair.incoming);
        const scaleX = toRect.width / Math.max(1, snap.fromRect.width);
        const scaleY = toRect.height / Math.max(1, snap.fromRect.height);
        const toTranslateX =
          toRect.left + toRect.width / 2 - snap.fromRect.width / 2;
        const toTranslateY =
          toRect.top + toRect.height / 2 - snap.fromRect.height / 2;

        morphOverlay.append(snap.proxy);
        if (typeof snap.proxy.animate === "function") {
          try {
            const anim = snap.proxy.animate(
              [
                {
                  transform: `translate3d(${snap.fromRect.left}px, ${snap.fromRect.top}px, 0) rotate(${snap.fromRotate}deg) scale(1, 1)`,
                  opacity: snap.fromOpacity,
                },
                {
                  transform: `translate3d(${toTranslateX}px, ${toTranslateY}px, 0) rotate(${toRotate}deg) scale(${scaleX}, ${scaleY})`,
                  opacity: toOpacity,
                },
              ],
              {
                duration: durationMs,
                easing: DEFAULT_EASING,
                fill: "forwards",
              },
            );
            animations.push(anim);
          } catch {
            // Proceed with backdrop cleanup if WAAPI throws in minimal environments.
          }
        }
      }

      host.append(morphOverlay);

      let backdropAnim: Animation | null = null;
      if (typeof backdropOverlay.animate === "function") {
        try {
          backdropAnim = backdropOverlay.animate(
            [{ opacity: 1 }, { opacity: 0 }],
            {
              duration: durationMs,
              easing: DEFAULT_EASING,
              fill: "forwards",
            },
          );
          animations.push(backdropAnim);
        } catch {
          // Fallback timer below handles cleanup.
        }
      }

      const primaryAnim = animations[0] ?? backdropAnim;
      if (primaryAnim) {
        primaryAnim.onfinish = cleanup;
        primaryAnim.oncancel = cleanup;
      } else {
        fallbackTimer = setTimeout(cleanup, durationMs);
      }
    } catch (error) {
      cleanup();
      throw error;
    }
  }
}
