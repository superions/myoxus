// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { Bound } from "@virgultum/core/primitives/gfx";
import { type SlideTransition, Viewport } from "@virgultum/core/runtime/gfx";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  PresentationTransitionController,
  resolveMorphPairs,
} from "../presentation-transition";

function createFakeFrame(id: string) {
  return {
    id,
    xywh: "[0,0,1280,720]",
    elementBound: new Bound(0, 0, 1280, 720),
    props: {},
  } as never;
}

describe("PresentationTransitionController", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  test("dispatches every transition type cleanly and removes overlay on finish", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const setViewportByBound = vi.fn();
    const onViewportCommitted = vi.fn();

    const animations: Array<{
      keyframes: Keyframe[];
      options: KeyframeAnimationOptions;
      cancel: ReturnType<typeof vi.fn>;
      onfinish: (() => void) | null;
      oncancel: (() => void) | null;
    }> = [];

    const origAnimate = HTMLElement.prototype.animate;
    HTMLElement.prototype.animate = vi.fn(function (
      this: HTMLElement,
      keyframes: Keyframe[] | PropertyIndexedKeyframes | null,
      options?: number | KeyframeAnimationOptions,
    ) {
      const record = {
        keyframes: (Array.isArray(keyframes) ? keyframes : []) as Keyframe[],
        options: (typeof options === "object" && options
          ? options
          : {}) as KeyframeAnimationOptions,
        cancel: vi.fn(),
        onfinish: null as (() => void) | null,
        oncancel: null as (() => void) | null,
      };
      animations.push(record);
      return record as unknown as Animation;
    }) as typeof HTMLElement.prototype.animate;

    try {
      const controller = new PresentationTransitionController();
      const targetBound = new Bound(1440, 0, 1280, 720);

      // 1. `none` -> instant viewport switch, zero overlays.
      controller.transitionTo({
        hostElement: host,
        viewport: { setViewportByBound },
        toFrame: createFakeFrame("f2"),
        targetBound,
        transition: { type: "none", durationMs: 0 },
        onViewportCommitted,
      });
      expect(setViewportByBound).toHaveBeenLastCalledWith(
        targetBound,
        [0, 0, 0, 0],
        false,
      );
      expect(
        host.querySelectorAll("[data-presentation-transition-overlay]").length,
      ).toBe(0);

      // 2. `pan` -> smooth camera fly, zero overlays.
      controller.transitionTo({
        hostElement: host,
        viewport: { setViewportByBound },
        toFrame: createFakeFrame("f2"),
        targetBound,
        transition: { type: "pan", durationMs: 500 },
        onViewportCommitted,
      });
      expect(setViewportByBound).toHaveBeenLastCalledWith(
        targetBound,
        [0, 0, 0, 0],
        true,
        true,
        expect.any(Function),
      );
      expect(
        host.querySelectorAll("[data-presentation-transition-overlay]").length,
      ).toBe(0);

      // 3. `fade`, `push`, `wipe`, `zoom`, and `morph` (fade fallback until DECK-13).
      const overlayCases: Array<{
        transition: SlideTransition;
        expectedVisual: string;
      }> = [
        {
          transition: { type: "fade", durationMs: 300 },
          expectedVisual: "fade",
        },
        {
          transition: { type: "push", durationMs: 500, direction: "right" },
          expectedVisual: "push",
        },
        {
          transition: { type: "wipe", durationMs: 500, direction: "up" },
          expectedVisual: "wipe",
        },
        {
          transition: { type: "zoom", durationMs: 800 },
          expectedVisual: "zoom",
        },
        {
          transition: { type: "morph", durationMs: 500 },
          expectedVisual: "fade",
        },
      ];

      for (const { transition, expectedVisual } of overlayCases) {
        controller.transitionTo({
          hostElement: host,
          viewport: { setViewportByBound },
          fromFrame: createFakeFrame("f1"),
          toFrame: createFakeFrame("f2"),
          targetBound,
          transition,
          onViewportCommitted,
        });
        const overlay = host.querySelector<HTMLElement>(
          "[data-presentation-transition-overlay]",
        );
        expect(overlay).not.toBeNull();
        expect(overlay?.dataset.transitionType).toBe(expectedVisual);
        expect(controller.active).toBe(true);

        const anim = animations[animations.length - 1]!;
        expect(anim.options.duration).toBe(transition.durationMs);
        anim.onfinish?.();
        expect(
          host.querySelectorAll("[data-presentation-transition-overlay]")
            .length,
        ).toBe(0);
        expect(controller.active).toBe(false);
      }

      controller.dispose();
    } finally {
      HTMLElement.prototype.animate = origAnimate;
    }
  });

  test("degrades immediately to direct cut under prefers-reduced-motion: reduce", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const setViewportByBound = vi.fn();
    const matchMediaSpy = vi.spyOn(window, "matchMedia").mockReturnValue({
      matches: true,
    } as MediaQueryList);

    try {
      const controller = new PresentationTransitionController();
      const targetBound = new Bound(0, 0, 1280, 720);
      controller.transitionTo({
        hostElement: host,
        viewport: { setViewportByBound },
        toFrame: createFakeFrame("f2"),
        targetBound,
        transition: { type: "push", durationMs: 500, direction: "left" },
      });

      expect(matchMediaSpy).toHaveBeenCalledWith(
        "(prefers-reduced-motion: reduce)",
      );
      expect(setViewportByBound).toHaveBeenCalledWith(
        targetBound,
        [0, 0, 0, 0],
        false,
      );
      expect(
        host.querySelectorAll("[data-presentation-transition-overlay]").length,
      ).toBe(0);
      expect(controller.active).toBe(false);
    } finally {
      matchMediaSpy.mockRestore();
    }
  });

  test("cancels cleanly on rapid consecutive transitions and removes overlays on dispose", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const setViewportByBound = vi.fn();
    const cancels: ReturnType<typeof vi.fn>[] = [];

    const origAnimate = HTMLElement.prototype.animate;
    HTMLElement.prototype.animate = vi.fn(() => {
      const cancel = vi.fn();
      cancels.push(cancel);
      return {
        cancel,
        onfinish: null,
        oncancel: null,
      } as unknown as Animation;
    }) as typeof HTMLElement.prototype.animate;

    try {
      const controller = new PresentationTransitionController();
      const boundA = new Bound(0, 0, 1280, 720);
      const boundB = new Bound(1440, 0, 1280, 720);

      controller.transitionTo({
        hostElement: host,
        viewport: { setViewportByBound },
        toFrame: createFakeFrame("f1"),
        targetBound: boundA,
        transition: { type: "fade", durationMs: 800 },
      });
      expect(
        host.querySelectorAll("[data-presentation-transition-overlay]").length,
      ).toBe(1);

      // Rapid second transition cancels the first animation and replaces its overlay.
      controller.transitionTo({
        hostElement: host,
        viewport: { setViewportByBound },
        toFrame: createFakeFrame("f2"),
        targetBound: boundB,
        transition: { type: "wipe", durationMs: 500, direction: "left" },
      });
      expect(cancels[0]).toHaveBeenCalledTimes(1);
      expect(
        host.querySelectorAll("[data-presentation-transition-overlay]").length,
      ).toBe(1);

      // Dispose cancels the active animation and guarantees zero orphaned DOM overlays.
      controller.dispose();
      expect(cancels[1]).toHaveBeenCalledTimes(1);
      expect(
        host.querySelectorAll("[data-presentation-transition-overlay]").length,
      ).toBe(0);
      expect(controller.active).toBe(false);
    } finally {
      HTMLElement.prototype.animate = origAnimate;
    }
  });

  test("resolveMorphPairs matches explicit morphKeys, duplicated-id morphKeys, and unambiguous semantic fallback", () => {
    const outOrig = {
      id: "shape-1",
      type: "shape",
      elementBound: new Bound(100, 100, 200, 100),
    } as never;
    const outExplicit = {
      id: "shape-2",
      type: "shape",
      morphKey: "hero-card",
      elementBound: new Bound(400, 100, 150, 150),
    } as never;
    const outTitle = {
      id: "etxt-1",
      flavour: "myoxus:edgeless-text",
      elementBound: new Bound(80, 40, 600, 60),
    } as never;

    const incDup = {
      id: "shape-1-copy",
      type: "shape",
      morphKey: "shape-1",
      elementBound: new Bound(220, 160, 320, 180),
    } as never;
    const incExplicit = {
      id: "shape-2-copy",
      type: "shape",
      morphKey: "hero-card",
      elementBound: new Bound(600, 200, 240, 240),
    } as never;
    const incTitle = {
      id: "etxt-2",
      flavour: "myoxus:edgeless-text",
      elementBound: new Bound(80, 60, 600, 60),
    } as never;

    const pairs = resolveMorphPairs(
      [outOrig, outExplicit, outTitle],
      [incDup, incExplicit, incTitle],
    );
    expect(pairs).toHaveLength(3);
    expect(pairs[0]).toMatchObject({
      key: "shape-1",
      matchSource: "morphKey",
      outgoing: outOrig,
      incoming: incDup,
    });
    expect(pairs[1]).toMatchObject({
      key: "hero-card",
      matchSource: "morphKey",
      outgoing: outExplicit,
      incoming: incExplicit,
    });
    expect(pairs[2]).toMatchObject({
      key: "kind:edgeless-text",
      matchSource: "semantic",
      outgoing: outTitle,
      incoming: incTitle,
    });
  });

  test("live morph uses GPU transform/opacity proxies, hides via data-morph-hidden without clobbering viewport visibility, and excludes canvas targets", () => {
    const host = document.createElement("div");
    const targetDom = document.createElement("div");
    targetDom.dataset.blockId = "etxt-b";
    // Simulate GfxViewportRendering starting an off-screen block as style.visibility="hidden".
    targetDom.style.visibility = "hidden";
    host.append(targetDom);
    document.body.append(host);

    const setViewportByBound = vi.fn();
    let activeSlideOffset = 0;
    const viewport = {
      zoom: 0.5,
      setViewportByBound: (
        bound: Bound,
        padding?: [number, number, number, number],
        smooth?: boolean,
      ) => {
        activeSlideOffset = bound.x;
        setViewportByBound(bound, padding, smooth);
      },
      toViewCoord: (x: number, y: number): [number, number] => [
        (x - activeSlideOffset) * 0.5,
        y * 0.5,
      ],
    };

    const recorded: Array<{
      keyframes: Keyframe[];
      cancel: ReturnType<typeof vi.fn>;
      onfinish: (() => void) | null;
      oncancel: (() => void) | null;
    }> = [];
    const origAnimate = HTMLElement.prototype.animate;
    HTMLElement.prototype.animate = vi.fn(function (
      this: HTMLElement,
      keyframes: Keyframe[] | PropertyIndexedKeyframes | null,
    ) {
      const rec = {
        keyframes: (Array.isArray(keyframes) ? keyframes : []) as Keyframe[],
        cancel: vi.fn(),
        onfinish: null as (() => void) | null,
        oncancel: null as (() => void) | null,
      };
      recorded.push(rec);
      return rec as unknown as Animation;
    }) as typeof HTMLElement.prototype.animate;

    try {
      const frameA = createFakeFrame("frame-a");
      const frameB = createFakeFrame("frame-b");
      const elA = {
        id: "etxt-a",
        flavour: "myoxus:edgeless-text",
        rotate: 0,
        opacity: 0.6,
        xywh: "[100,80,200,100]",
        elementBound: new Bound(100, 80, 200, 100),
      };
      const elB = {
        id: "etxt-b",
        flavour: "myoxus:edgeless-text",
        props: { morphKey: "etxt-a" },
        rotate: 15,
        opacity: 1,
        xywh: "[1640,200,400,160]",
        elementBound: new Bound(1640, 200, 400, 160),
      };
      const frameManager = {
        resolveFrameContents: (frame: unknown) =>
          frame === frameA ? [elA as never] : [elB as never],
      };

      const restoreCanvas = vi.fn();
      const excludeElementsTemporarily = vi.fn(() => restoreCanvas);

      const controller = new PresentationTransitionController();
      const targetBound = new Bound(1440, 0, 1280, 720);

      controller.transitionTo({
        hostElement: host,
        viewport,
        frameManager,
        fromFrame: frameA,
        toFrame: frameB,
        targetBound,
        transition: { type: "morph", durationMs: 500 },
        excludeElementsTemporarily,
      });

      const morphOverlay = host.querySelector<HTMLElement>(
        '[data-transition-type="morph"]',
      );
      expect(morphOverlay).not.toBeNull();
      expect(
        morphOverlay?.querySelector('[data-morph-proxy="etxt-a"]'),
      ).not.toBeNull();
      // Target DOM element is hidden via attribute while inline style.visibility stays owned by GfxViewportRendering.
      expect(targetDom.getAttribute("data-morph-hidden")).toBe("true");
      expect(excludeElementsTemporarily).toHaveBeenCalledWith(
        new Set(["etxt-b"]),
      );
      // Simulate GfxViewportRendering's rAF revealing the now-in-viewport block during the morph.
      targetDom.style.visibility = "visible";

      // Proxy keyframes use GPU-only transform + opacity (center-aligned translate3d + rotate + scale).
      expect(recorded[0]!.keyframes).toEqual([
        {
          transform: "translate3d(50px, 40px, 0) rotate(0deg) scale(1, 1)",
          opacity: 0.6,
        },
        {
          transform: "translate3d(150px, 115px, 0) rotate(15deg) scale(2, 1.6)",
          opacity: 1,
        },
      ]);

      // Early cancellation removes attribute & restores canvas exclusions without overwriting style.visibility.
      controller.cancel();
      expect(targetDom.getAttribute("data-morph-hidden")).toBeNull();
      expect(targetDom.style.visibility).toBe("visible");
      expect(restoreCanvas).toHaveBeenCalledTimes(1);
      expect(
        host.querySelectorAll("[data-presentation-transition-overlay]").length,
      ).toBe(0);
      expect(controller.active).toBe(false);

      // Normal completion also cleans up cleanly.
      activeSlideOffset = 0;
      controller.transitionTo({
        hostElement: host,
        viewport,
        frameManager,
        fromFrame: frameA,
        toFrame: frameB,
        targetBound,
        transition: { type: "morph", durationMs: 500 },
        excludeElementsTemporarily,
      });
      expect(targetDom.getAttribute("data-morph-hidden")).toBe("true");
      recorded[recorded.length - 2]!.onfinish?.();
      expect(targetDom.getAttribute("data-morph-hidden")).toBeNull();
      expect(targetDom.style.visibility).toBe("visible");
      expect(restoreCanvas).toHaveBeenCalledTimes(2);
      expect(
        host.querySelectorAll("[data-presentation-transition-overlay]").length,
      ).toBe(0);
      controller.dispose();
    } finally {
      HTMLElement.prototype.animate = origAnimate;
    }
  });

  test("morph clones custom elements as inert divs, strips inner rotate, honors edgeless-text scale, and pan cancels smooth animation", () => {
    const customTag = "test-morph-throwing-ce";
    if (!customElements.get(customTag)) {
      customElements.define(
        customTag,
        class extends HTMLElement {
          connectedCallback() {
            if (this.hasAttribute("data-throw-on-clone")) {
              throw new Error(
                "custom element connectedCallback must not run in morph clone",
              );
            }
          }
        },
      );
    }

    const host = document.createElement("div");
    const sourceDom = document.createElement("div");
    sourceDom.dataset.blockId = "etxt-scaled";
    sourceDom.className = "block-idle";
    const innerContainer = document.createElement("div");
    innerContainer.className = "edgeless-text-block-container";
    innerContainer.style.transform = "rotate(25deg)";
    const ce = document.createElement(customTag);
    ce.setAttribute("data-throw-on-clone", "true");
    ce.textContent = "Scaled heading";
    innerContainer.append(ce);
    sourceDom.append(innerContainer);
    host.append(sourceDom);
    document.body.append(host);

    const cancelSmoothAnimation = vi.fn();
    let activeSlideOffset = 0;
    const viewport = {
      zoom: 0.5,
      cancelSmoothAnimation,
      setViewportByBound: (bound: Bound) => {
        activeSlideOffset = bound.x;
      },
      toViewCoord: (x: number, y: number): [number, number] => [
        (x - activeSlideOffset) * 0.5,
        y * 0.5,
      ],
    };

    const origAnimate = HTMLElement.prototype.animate;
    HTMLElement.prototype.animate = vi.fn(() => ({
      cancel: vi.fn(),
      onfinish: null,
      oncancel: null,
    })) as unknown as typeof HTMLElement.prototype.animate;

    try {
      const frameA = createFakeFrame("frame-a");
      const frameB = createFakeFrame("frame-b");
      const elA = {
        id: "etxt-scaled",
        flavour: "myoxus:edgeless-text",
        props: { scale: 2 },
        rotate: 25,
        opacity: 1,
        xywh: "[100,80,400,200]",
        elementBound: new Bound(100, 80, 400, 200),
      };
      const elB = {
        id: "etxt-scaled-b",
        flavour: "myoxus:edgeless-text",
        props: { morphKey: "etxt-scaled", scale: 2 },
        rotate: 0,
        opacity: 1,
        xywh: "[1600,80,400,200]",
        elementBound: new Bound(1600, 80, 400, 200),
      };
      const frameManager = {
        resolveFrameContents: (frame: unknown) =>
          frame === frameA ? [elA as never] : [elB as never],
      };

      const controller = new PresentationTransitionController();
      controller.transitionTo({
        hostElement: host,
        viewport,
        frameManager,
        fromFrame: frameA,
        toFrame: frameB,
        targetBound: new Bound(1440, 0, 1280, 720),
        transition: { type: "morph", durationMs: 400 },
      });

      const proxy = host.querySelector<HTMLElement>(
        '[data-morph-proxy="etxt-scaled"]',
      );
      expect(proxy).not.toBeNull();
      expect(proxy?.querySelector(customTag)).toBeNull();
      expect(
        proxy?.querySelector(`[data-morph-source-tag="${customTag}"]`)
          ?.textContent,
      ).toBe("Scaled heading");

      const cloneRoot = proxy?.firstElementChild as HTMLElement | null;
      expect(cloneRoot?.classList.contains("block-idle")).toBe(false);
      expect(cloneRoot?.style.width).toBe("200px");
      expect(cloneRoot?.style.height).toBe("100px");
      expect(cloneRoot?.style.transform).toBe("scale(1, 1)");

      const clonedInner = proxy?.querySelector<HTMLElement>(
        ".edgeless-text-block-container",
      );
      expect(clonedInner?.style.transform).toBe("none");

      controller.transitionTo({
        hostElement: host,
        viewport,
        fromFrame: frameA,
        toFrame: frameB,
        targetBound: new Bound(1440, 0, 1280, 720),
        transition: { type: "pan", durationMs: 400 },
      });
      expect(controller.active).toBe(true);
      controller.cancel();
      expect(cancelSmoothAnimation).toHaveBeenCalledTimes(1);
      expect(controller.active).toBe(false);
    } finally {
      HTMLElement.prototype.animate = origAnimate;
      host.remove();
    }
  });

  test("morph preserves image CSS sizing rules, avoids double-scaling notes, and pan clears active on completion", () => {
    const host = document.createElement("div");
    const noteDom = document.createElement("div");
    noteDom.dataset.blockId = "note-scaled";
    noteDom.style.width = "200px";
    noteDom.style.height = "150px";
    const noteInner = document.createElement("div");
    noteInner.style.transform = "scale(2)";
    noteDom.append(noteInner);
    host.append(noteDom);
    document.body.append(host);

    let onPanDone: (() => void) | undefined;
    let activeSlideOffset = 0;
    const viewport = {
      zoom: 0.5,
      cancelSmoothAnimation: vi.fn(),
      setViewportByBound: (
        bound: Bound,
        _padding?: [number, number, number, number],
        _smooth?: boolean,
        _force?: boolean,
        onComplete?: () => void,
      ) => {
        activeSlideOffset = bound.x;
        onPanDone = onComplete;
      },
      toViewCoord: (x: number, y: number): [number, number] => [
        (x - activeSlideOffset) * 0.5,
        y * 0.5,
      ],
    };

    const origAnimate = HTMLElement.prototype.animate;
    HTMLElement.prototype.animate = vi.fn(() => ({
      cancel: vi.fn(),
      onfinish: null,
      oncancel: null,
    })) as unknown as typeof HTMLElement.prototype.animate;

    try {
      const frameA = createFakeFrame("frame-a");
      const frameB = createFakeFrame("frame-b");
      const noteA = {
        id: "note-scaled",
        flavour: "myoxus:note",
        props: { edgeless: { scale: 2 } },
        rotate: 0,
        opacity: 1,
        xywh: "[100,80,400,300]",
        elementBound: new Bound(100, 80, 400, 300),
      };
      const noteB = {
        id: "note-scaled-b",
        flavour: "myoxus:note",
        props: { morphKey: "note-scaled", edgeless: { scale: 2 } },
        rotate: 0,
        opacity: 1,
        xywh: "[1600,80,400,300]",
        elementBound: new Bound(1600, 80, 400, 300),
      };
      const frameManager = {
        resolveFrameContents: (frame: unknown) =>
          frame === frameA ? [noteA as never] : [noteB as never],
      };

      const controller = new PresentationTransitionController();
      controller.transitionTo({
        hostElement: host,
        viewport,
        frameManager,
        fromFrame: frameA,
        toFrame: frameB,
        targetBound: new Bound(1440, 0, 1280, 720),
        transition: { type: "morph", durationMs: 400 },
      });

      const styleEl = document.getElementById(
        "myoxus-presentation-transition-styles",
      );
      expect(styleEl?.textContent).toContain(
        '[data-morph-source-tag="myoxus-edgeless-image"] .resizable-img img',
      );

      const proxy = host.querySelector<HTMLElement>(
        '[data-morph-proxy="note-scaled"]',
      );
      const cloneRoot = proxy?.firstElementChild as HTMLElement | null;
      // Note host stays at pre-scale 200x150 with zoom-only scale(0.5, 0.5),
      // leaving inner `scale(2)` intact without double-scaling.
      expect(cloneRoot?.style.width).toBe("200px");
      expect(cloneRoot?.style.height).toBe("150px");
      expect(cloneRoot?.style.transform).toBe("scale(0.5, 0.5)");

      controller.transitionTo({
        hostElement: host,
        viewport,
        fromFrame: frameA,
        toFrame: frameB,
        targetBound: new Bound(1440, 0, 1280, 720),
        transition: { type: "pan", durationMs: 400 },
      });
      expect(controller.active).toBe(true);
      onPanDone?.();
      expect(controller.active).toBe(false);

      // Synchronous cancel inside `setViewportByBound` (simulating resize force-complete)
      // must never leak morphOverlay or leave `data-morph-hidden="true"` stuck on DOM nodes.
      const targetDom = document.createElement("div");
      targetDom.dataset.blockId = "note-scaled-b";
      host.append(targetDom);
      const cancelDuringViewport = {
        ...viewport,
        setViewportByBound: (bound: Bound) => {
          activeSlideOffset = bound.x;
          controller.cancel();
        },
      };
      controller.transitionTo({
        hostElement: host,
        viewport: cancelDuringViewport,
        frameManager,
        fromFrame: frameA,
        toFrame: frameB,
        targetBound: new Bound(1440, 0, 1280, 720),
        transition: { type: "morph", durationMs: 400 },
      });
      expect(controller.active).toBe(false);
      expect(targetDom.getAttribute("data-morph-hidden")).toBeNull();
      expect(
        host.querySelectorAll("[data-presentation-transition-overlay]").length,
      ).toBe(0);
    } finally {
      HTMLElement.prototype.animate = origAnimate;
      host.remove();
    }
  });

  test("pan invokes onViewportCommitted on synchronous completion, preserves re-entrant pans, and smooth epsilon zoom emits viewportUpdated", () => {
    const controller = new PresentationTransitionController();
    const boundA = new Bound(0, 0, 1280, 720);
    const boundB = new Bound(1440, 0, 1280, 720);

    // 1. Synchronous pan completion (already at target bound) must still fire onViewportCommitted.
    const cancelSmoothSync = vi.fn();
    const onCommittedSync = vi.fn();
    controller.transitionTo({
      hostElement: null,
      viewport: {
        cancelSmoothAnimation: cancelSmoothSync,
        setViewportByBound: (_bound, _padding, _smooth, _force, onComplete) => {
          onComplete?.();
        },
      },
      toFrame: createFakeFrame("f1"),
      targetBound: boundA,
      transition: { type: "pan", durationMs: 400 },
      onViewportCommitted: onCommittedSync,
    });
    expect(onCommittedSync).toHaveBeenCalledTimes(1);
    expect(cancelSmoothSync).not.toHaveBeenCalled();
    expect(controller.active).toBe(false);

    // 2. Re-entrant pan triggered inside onViewportCommitted must not be cancelled when the outer pan returns.
    const cancelSmoothReentrant = vi.fn();
    const completeCallbacks: Array<() => void> = [];
    const reentrantViewport = {
      cancelSmoothAnimation: cancelSmoothReentrant,
      setViewportByBound: (
        _bound: Bound,
        _padding?: [number, number, number, number],
        _smooth?: boolean,
        _force?: boolean,
        onComplete?: () => void,
      ) => {
        if (onComplete) completeCallbacks.push(onComplete);
      },
    };
    controller.transitionTo({
      hostElement: null,
      viewport: reentrantViewport,
      toFrame: createFakeFrame("f1"),
      targetBound: boundA,
      transition: { type: "pan", durationMs: 400 },
      onViewportCommitted: () => {
        controller.transitionTo({
          hostElement: null,
          viewport: reentrantViewport,
          toFrame: createFakeFrame("f2"),
          targetBound: boundB,
          transition: { type: "pan", durationMs: 400 },
        });
      },
    });
    // Only the first pan was cancelled when the re-entrant transitionTo() ran; the second stays active.
    expect(cancelSmoothReentrant).toHaveBeenCalledTimes(1);
    expect(controller.active).toBe(true);
    completeCallbacks[1]?.();
    expect(controller.active).toBe(false);

    // 3. Smooth epsilon zoom with zero pan delta must emit viewportUpdated and complete synchronously.
    const viewport = new Viewport();
    viewport.setRect(0, 0, 1280, 720);
    viewport.setViewport(1, [640, 360], false, false);
    const updates: Array<{ zoom: number; center: number[] }> = [];
    const sub = viewport.viewportUpdated.subscribe((u) => updates.push(u));
    const onSmoothComplete = vi.fn();
    const targetZoom = 1 + 1e-7;
    viewport.setViewport(targetZoom, [640, 360], true, false, onSmoothComplete);
    sub.unsubscribe();
    expect(viewport.zoom).toBe(targetZoom);
    expect(updates).toHaveLength(1);
    expect(updates[0]?.zoom).toBe(targetZoom);
    expect(onSmoothComplete).toHaveBeenCalledTimes(1);

    controller.dispose();
  });

  test("morph avoids double-scaling nested frames and honors borderless shapes and pixel radii", () => {
    const host = document.createElement("div");
    const nestedFrameDom = document.createElement("div");
    nestedFrameDom.dataset.blockId = "nested-frame-a";
    nestedFrameDom.style.width = "200px";
    nestedFrameDom.style.height = "120px";
    host.append(nestedFrameDom);
    document.body.append(host);

    let activeSlideOffset = 0;
    const viewport = {
      zoom: 0.5,
      cancelSmoothAnimation: vi.fn(),
      setViewportByBound: (bound: Bound) => {
        activeSlideOffset = bound.x;
      },
      toViewCoord: (x: number, y: number): [number, number] => [
        (x - activeSlideOffset) * 0.5,
        y * 0.5,
      ],
    };

    const origAnimate = HTMLElement.prototype.animate;
    HTMLElement.prototype.animate = vi.fn(() => ({
      cancel: vi.fn(),
      onfinish: null,
      oncancel: null,
    })) as unknown as typeof HTMLElement.prototype.animate;

    try {
      const frameA = createFakeFrame("frame-a");
      const frameB = createFakeFrame("frame-b");
      const nestedFrameA = {
        id: "nested-frame-a",
        flavour: "myoxus:frame",
        props: { morphKey: "nested-box" },
        rotate: 0,
        opacity: 1,
        xywh: "[100,100,400,240]",
        elementBound: new Bound(100, 100, 400, 240),
      };
      const nestedFrameB = {
        id: "nested-frame-b",
        flavour: "myoxus:frame",
        props: { morphKey: "nested-box" },
        rotate: 0,
        opacity: 1,
        xywh: "[1540,100,400,240]",
        elementBound: new Bound(1540, 100, 400, 240),
      };
      const borderlessShapeA = {
        id: "shape-borderless-a",
        type: "shape",
        morphKey: "pill-card",
        filled: true,
        fillColor: "#2563eb",
        strokeColor: "#111827",
        strokeWidth: 4,
        strokeStyle: "none",
        shapeType: "rect",
        radius: 12,
        rotate: 0,
        opacity: 1,
        xywh: "[100,400,300,100]",
        elementBound: new Bound(100, 400, 300, 100),
      };
      const borderlessShapeB = {
        ...borderlessShapeA,
        id: "shape-borderless-b",
        xywh: "[1540,400,300,100]",
        elementBound: new Bound(1540, 400, 300, 100),
      };

      const frameManager = {
        resolveFrameContents: (frame: unknown) =>
          frame === frameA
            ? [nestedFrameA as never, borderlessShapeA as never]
            : [nestedFrameB as never, borderlessShapeB as never],
      };

      const controller = new PresentationTransitionController();
      controller.transitionTo({
        hostElement: host,
        viewport,
        frameManager,
        fromFrame: frameA,
        toFrame: frameB,
        targetBound: new Bound(1440, 0, 1280, 720),
        transition: { type: "morph", durationMs: 400 },
      });

      const frameProxy = host.querySelector<HTMLElement>(
        '[data-morph-proxy="nested-box"]',
      );
      const frameClone = frameProxy?.firstElementChild as HTMLElement | null;
      expect(frameClone?.style.width).toBe("100%");
      expect(frameClone?.style.height).toBe("100%");
      expect(frameClone?.style.transform).toBe("none");

      const shapeProxy = host.querySelector<HTMLElement>(
        '[data-morph-proxy="pill-card"]',
      );
      expect(shapeProxy?.style.borderStyle).toBe("none");
      expect(shapeProxy?.style.borderRadius).toBe("6px");

      controller.dispose();
    } finally {
      HTMLElement.prototype.animate = origAnimate;
      host.remove();
    }
  });

  test("excludes non-proxyable vector primitives from morph pairs and renders SVG polygon proxies for diamond/contour shapes", () => {
    const connA = {
      id: "conn-a",
      type: "connector",
      morphKey: "arrow-1",
      elementBound: new Bound(0, 0, 100, 20),
    } as never;
    const connB = {
      id: "conn-b",
      type: "connector",
      morphKey: "arrow-1",
      elementBound: new Bound(1440, 0, 100, 20),
    } as never;
    const brushA = {
      id: "brush-a",
      type: "brush",
      morphKey: "ink-1",
      elementBound: new Bound(0, 0, 100, 20),
    } as never;
    const brushB = {
      id: "brush-b",
      type: "brush",
      morphKey: "ink-1",
      elementBound: new Bound(1440, 0, 100, 20),
    } as never;
    expect(resolveMorphPairs([connA, brushA], [connB, brushB])).toHaveLength(0);

    const host = document.createElement("div");
    document.body.append(host);
    const origAnimate = HTMLElement.prototype.animate;
    HTMLElement.prototype.animate = (() => ({
      cancel: vi.fn(),
      onfinish: null,
      oncancel: null,
    })) as never;

    try {
      let activeSlideOffset = 0;
      const viewport = {
        zoom: 0.5,
        setViewportByBound: (bound: Bound) => {
          activeSlideOffset = bound.x;
        },
        toViewCoord: (x: number, y: number): [number, number] => [
          (x - activeSlideOffset) * 0.5,
          y * 0.5,
        ],
      };
      const frameA = createFakeFrame("frame-a");
      const frameB = createFakeFrame("frame-b");
      const contourA = {
        id: "shape-chevron-a",
        type: "shape",
        morphKey: "chevron-1",
        filled: true,
        fillColor: "#2563eb",
        strokeColor: "#111827",
        strokeWidth: 2,
        strokeStyle: "solid",
        shapeType: "rect",
        contour: [
          [0, 0],
          [0.8, 0],
          [1, 0.5],
          [0.8, 1],
          [0, 1],
        ],
        text: { toString: () => "Step 1" },
        rotate: 0,
        opacity: 1,
        xywh: "[100,100,200,100]",
        elementBound: new Bound(100, 100, 200, 100),
      };
      const contourB = {
        ...contourA,
        id: "shape-chevron-b",
        xywh: "[1540,100,200,100]",
        elementBound: new Bound(1540, 100, 200, 100),
      };

      const controller = new PresentationTransitionController();
      controller.transitionTo({
        hostElement: host,
        viewport,
        frameManager: {
          resolveFrameContents: (frame: unknown) =>
            frame === frameA ? [contourA as never] : [contourB as never],
        },
        fromFrame: frameA,
        toFrame: frameB,
        targetBound: new Bound(1440, 0, 1280, 720),
        transition: { type: "morph", durationMs: 400 },
      });

      const proxy = host.querySelector<HTMLElement>(
        '[data-morph-proxy="chevron-1"]',
      );
      const polygon = proxy?.querySelector("svg polygon");
      expect(polygon).not.toBeNull();
      expect(polygon?.getAttribute("fill")).toBe("#2563eb");
      expect(proxy?.querySelector("span")?.textContent).toBe("Step 1");

      controller.dispose();
    } finally {
      HTMLElement.prototype.animate = origAnimate;
      host.remove();
    }
  });
});
