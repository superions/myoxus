// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Button,
  Divider,
  Group,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Scrollable,
  Stack,
} from "@myoxus/ui-facade";
import { effect } from "@preact/signals-core";
import {
  EdgelessFrameManagerIdentifier,
  isFrameBlock,
  type NavigatorMode,
  PresentationTransitionController,
  PresentTool,
} from "@virgultum/editor/blocks/frame";
import {
  DefaultTool,
  EdgelessCRUDIdentifier,
  EdgelessLegacySlotIdentifier,
  getSurfaceBlock,
  getSurfaceComponent,
} from "@virgultum/editor/blocks/surface";
import type { FrameBlockModel } from "@virgultum/editor/model";
import { PanTool } from "@virgultum/editor/gfx/pointer";
import { Bound, clamp } from "@virgultum/editor/global/gfx";
import {
  EditPropsStore,
  type EditorCanvasDockControls,
  type EditorCanvasPopoverControls,
  EditorI18nProvider,
  type EditorI18nMessage,
  editorMessage,
  resolveEditorMessage,
  ThemeProvider,
  ViewportElementProvider,
} from "@virgultum/editor/shared/services";
import { editorToast } from "@virgultum/editor/shared/utils";
import {
  generateKeyBetweenV2,
  GfxControllerIdentifier,
  type ToolOptions,
} from "@virgultum/editor/std/gfx";
import { useCallback, useEffect, useRef, useState } from "react";

import { EditorCanvasPopover } from "./canvas-popover";
import { EditorCanvasTool } from "./canvas-toolbar";

function isPresentingToolOption(
  option: { toolType?: unknown; options?: unknown } | null | undefined,
): boolean {
  if (!option) return false;
  if (option.toolType === PresentTool) return true;
  if (option.toolType === PanTool) {
    return (
      (option.options as { returnToTool?: string } | undefined)
        ?.returnToTool === PresentTool.toolName
    );
  }
  return false;
}

function findNearestVisibleFrameIndex(
  frames: readonly FrameBlockModel[],
  fromIndex: number,
): number {
  if (frames.length === 0) return 0;
  const start = clamp(fromIndex, 0, frames.length - 1);
  for (let i = start; i < frames.length; i++) {
    if (frames[i]?.props.hidden !== true) return i;
  }
  for (let i = start - 1; i >= 0; i--) {
    if (frames[i]?.props.hidden !== true) return i;
  }
  return start;
}

type PresentationProps = {
  readonly edgeless: EditorCanvasDockControls["edgeless"];
  readonly frameMenuShow: boolean;
  readonly settingMenuShow: boolean;
  readonly notesOpen?: boolean;
  readonly setFrameMenuShow: (open: boolean) => void;
  readonly setSettingMenuShow: (open: boolean) => void;
  readonly setNotesOpen?: (
    open: boolean | ((prev: boolean) => boolean),
  ) => void;
};

function isEditableKeyboardTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (
    target instanceof HTMLInputElement ||
    target instanceof HTMLTextAreaElement ||
    target instanceof HTMLSelectElement ||
    target.isContentEditable
  ) {
    return true;
  }
  return Boolean(target.closest("input, textarea, select, [contenteditable]"));
}

function requestElementFullscreen(element: Element) {
  if (element.requestFullscreen) {
    element.requestFullscreen().catch(() => {
      // Headless or policy-restricted contexts reject fullscreen without user gesture.
    });
  } else if (
    "webkitRequestFullscreen" in element &&
    element.webkitRequestFullscreen instanceof Function
  ) {
    element.webkitRequestFullscreen();
  }
}

/**
 * Direct AGPL React/signal controller for Edgeless Presentation mode.
 * Coordinates frame stepping, fullscreen, playback settings, drag reordering,
 * and global hotkeys without an intermediate custom element.
 */
export function EditorPresentationToolbar({
  presentation,
}: {
  presentation: PresentationProps;
}) {
  const {
    edgeless,
    frameMenuShow,
    settingMenuShow,
    notesOpen: controlledNotesOpen,
    setFrameMenuShow,
    setSettingMenuShow,
    setNotesOpen: setControlledNotesOpen,
  } = presentation;
  const std = edgeless.std;
  const gfx = std.get(GfxControllerIdentifier);
  const frameManager = std.get(EdgelessFrameManagerIdentifier);
  const editProps = std.get(EditPropsStore);
  const slots = std.get(EdgelessLegacySlotIdentifier);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;

  // Close any open right Tools drawer automatically when Presentation mode mounts so slides render full-bleed.
  useEffect(() => {
    workbench?.closeContextPanel();
  }, [workbench]);

  const resolveText = useCallback(
    (message: EditorI18nMessage) =>
      resolveEditorMessage(
        message,
        std.getOptional(EditorI18nProvider) ?? undefined,
      ),
    [std],
  );

  const initialFrameIndex = () => {
    const frames = frameManager.frames;
    const toolOption = gfx.tool.currentToolOption$.peek();
    const opts = toolOption?.options as ToolOptions<PresentTool> | undefined;
    if (opts?.startFrameId) {
      const idx = frames.findIndex((f) => f.id === opts.startFrameId);
      if (idx !== -1) return idx;
    }
    const selected = gfx.selection.selectedElements[0];
    if (selected && isFrameBlock(selected)) {
      const idx = frames.findIndex((f) => f.id === selected.id);
      if (idx !== -1) return idx;
    }
    const firstVisible = frames.findIndex((f) => f.props.hidden !== true);
    return firstVisible !== -1 ? firstVisible : 0;
  };

  const [currentFrameIndex, setCurrentFrameIndex] = useState(initialFrameIndex);
  const [localNotesOpen, setLocalNotesOpen] = useState(false);
  const notesOpen = controlledNotesOpen ?? localNotesOpen;
  const setNotesOpen = setControlledNotesOpen ?? setLocalNotesOpen;
  const [navigatorMode, setNavigatorMode] = useState<NavigatorMode>(() => {
    const toolOption = gfx.tool.currentToolOption$.peek();
    const opts = toolOption?.options as ToolOptions<PresentTool> | undefined;
    if (opts?.mode) return opts.mode;
    return editProps.getStorage("presentFillScreen") === true ? "fill" : "fit";
  });
  const [blackBackground, setBlackBackground] = useState<boolean>(
    () => editProps.getStorage("presentBlackBackground") ?? true,
  );
  const [hideToolbar, setHideToolbar] = useState<boolean>(() =>
    Boolean(editProps.getStorage("presentHideToolbar")),
  );
  const [fullscreenActive, setFullscreenActive] = useState<boolean>(() =>
    Boolean(document.fullscreenElement),
  );
  const [, bumpRevision] = useState(0);

  const currentFrameIndexRef = useRef(currentFrameIndex);
  const activeFrameIdRef = useRef<string | null>(
    frameManager.frames[currentFrameIndex]?.id ?? null,
  );
  const navigatorModeRef = useRef(navigatorMode);
  navigatorModeRef.current = navigatorMode;
  const notesOpenRef = useRef(notesOpen);
  notesOpenRef.current = notesOpen;
  const frameMenuShowRef = useRef(frameMenuShow);
  frameMenuShowRef.current = frameMenuShow;
  const settingMenuShowRef = useRef(settingMenuShow);
  settingMenuShowRef.current = settingMenuShow;
  const fullScreenModeRef = useRef(true);
  const cachedIndexRef = useRef(currentFrameIndex);
  const initializedPresentToolRef = useRef(false);
  const lastHandledToolOptionRef = useRef<unknown>(null);
  const transitionControllerRef =
    useRef<PresentationTransitionController | null>(null);
  useEffect(() => {
    const controller = new PresentationTransitionController();
    transitionControllerRef.current = controller;
    return () => {
      controller.dispose();
      if (transitionControllerRef.current === controller) {
        transitionControllerRef.current = null;
      }
    };
  }, []);

  const moveToFrame = useCallback(
    (
      index: number,
      forceMove = false,
      options?: {
        animate?: boolean;
        fromFrame?: FrameBlockModel | null;
        stepDirection?: 1 | -1;
      },
    ) => {
      const currentToolOption = gfx.tool.currentToolOption$.peek();
      const toolOptions = currentToolOption?.options as
        ToolOptions<PresentTool> | undefined;

      if (
        currentToolOption?.toolType === PresentTool &&
        toolOptions?.restoredAfterPan &&
        !forceMove
      ) {
        const currentTool = gfx.tool.currentTool$.peek();
        if (currentTool?.activatedOption) {
          currentTool.activatedOption.restoredAfterPan = false;
        }
        return;
      }

      const frames = frameManager.frames;
      if (frames.length === 0) return;
      const clampedIndex = clamp(index, 0, frames.length - 1);
      const frame = frames[clampedIndex];
      if (!frame) return;
      activeFrameIdRef.current = frame.id;

      const viewport = gfx.viewport;
      let bound = Bound.deserialize(frame.xywh);
      if (navigatorModeRef.current === "fill") {
        const vb = viewport.viewportBounds;
        const center = bound.center;
        let w: number;
        let h: number;
        if (vb.w / vb.h > bound.w / bound.h) {
          w = bound.w;
          h = (w * vb.h) / vb.w;
        } else {
          h = bound.h;
          w = (h * vb.w) / vb.h;
        }
        bound = Bound.fromCenter(center, w, h);
      }

      const controller = transitionControllerRef.current;
      if (options?.animate && controller) {
        const surface =
          typeof edgeless.store.getModelsByFlavour === "function"
            ? getSurfaceBlock(edgeless.store)
            : null;
        const transition =
          frame.props.transition ??
          surface?.props?.presentationDeckMeta?.defaultTransition;
        const viewportElement =
          std.getOptional(ViewportElementProvider)?.viewportElement ?? null;
        const surfaceComponent = getSurfaceComponent(std);
        const themeProvider = std.getOptional(ThemeProvider);
        controller.transitionTo({
          hostElement: viewportElement,
          viewport,
          frameManager,
          fromFrame: options.fromFrame ?? null,
          toFrame: frame,
          targetBound: bound,
          transition,
          stepDirection: options.stepDirection,
          onViewportCommitted: () => slots.navigatorFrameChanged.next(frame),
          excludeElementsTemporarily: surfaceComponent?.renderer
            ? (ids) => surfaceComponent.renderer.excludeElementsTemporarily(ids)
            : undefined,
          resolveColor: themeProvider
            ? (color) => themeProvider.generateColorProperty(color as never)
            : undefined,
        });
        return;
      }

      controller?.cancel();
      viewport.setViewportByBound(bound, [0, 0, 0, 0], false);
      slots.navigatorFrameChanged.next(frame);
    },
    [edgeless.store, frameManager, gfx, slots, std],
  );

  const exitPresentation = useCallback(() => {
    transitionControllerRef.current?.cancel();
    if (edgeless.store.readonly) {
      gfx.tool.setTool(PanTool, { panning: false });
    } else {
      gfx.tool.setTool(DefaultTool);
    }
    if (document.fullscreenElement) {
      document.exitFullscreen().catch(() => {});
    }
    editProps.setStorage("presentNoFrameToastShown", false);
  }, [edgeless.store, editProps, gfx]);

  const stepFrame = useCallback(
    (delta: -1 | 1) => {
      const frames = frameManager.frames;
      if (frames.length === 0) return;
      const current = clamp(currentFrameIndexRef.current, 0, frames.length - 1);
      if (current !== currentFrameIndexRef.current) {
        currentFrameIndexRef.current = current;
        cachedIndexRef.current = current;
        setCurrentFrameIndex(current);
      }
      const hasVisible = frames.some((f) => f.props.hidden !== true);

      let next = -1;
      for (
        let candidate = current + delta;
        candidate >= 0 && candidate < frames.length;
        candidate += delta
      ) {
        if (!hasVisible || frames[candidate]?.props.hidden !== true) {
          next = candidate;
          break;
        }
      }

      if (next === -1) {
        if (delta === 1) {
          editorToast(
            edgeless.host,
            editorMessage(
              "com.myoxus.editor.presentation.last-frame",
              "You have reached the last frame",
            ),
          );
        } else {
          editorToast(
            edgeless.host,
            editorMessage(
              "com.myoxus.editor.presentation.first-frame",
              "You have reached the first frame",
            ),
          );
        }
        return;
      }

      const fromFrame = frames[current] ?? null;
      cachedIndexRef.current = next;
      currentFrameIndexRef.current = next;
      activeFrameIdRef.current = frames[next]?.id ?? null;
      setCurrentFrameIndex(next);
      moveToFrame(next, true, {
        animate: true,
        fromFrame,
        stepDirection: delta,
      });
    },
    [edgeless.host, frameManager, moveToFrame],
  );

  const toggleFullScreen = useCallback(() => {
    if (document.fullscreenElement) {
      fullScreenModeRef.current = false;
      document.exitFullscreen().catch(() => {});
    } else {
      const { viewportElement } = std.get(ViewportElementProvider);
      fullScreenModeRef.current = true;
      requestElementFullscreen(viewportElement);
    }
  }, [std]);

  const handleFillScreenChange = useCallback(
    (checked: boolean) => {
      const nextMode: NavigatorMode = checked ? "fill" : "fit";
      navigatorModeRef.current = nextMode;
      setNavigatorMode(nextMode);
      editProps.setStorage("presentFillScreen", checked);
      slots.navigatorSettingUpdated.next({ fillScreen: checked });
      moveToFrame(currentFrameIndexRef.current, true);
    },
    [editProps, moveToFrame, slots],
  );

  const handleBlackBackgroundChange = useCallback(
    (checked: boolean) => {
      setBlackBackground(checked);
      slots.navigatorSettingUpdated.next({ blackBackground: checked });
      editProps.setStorage("presentBlackBackground", checked);
    },
    [editProps, slots],
  );

  const handleHideToolbarChange = useCallback(
    (checked: boolean) => {
      setHideToolbar(checked);
      editProps.setStorage("presentHideToolbar", checked);
      slots.navigatorSettingUpdated.next({ hideToolbar: checked });
    },
    [editProps, slots],
  );

  const jumpToFrame = useCallback(
    (frameId: string) => {
      const frames = frameManager.frames;
      const idx = frames.findIndex((frame) => frame.id === frameId);
      if (idx === -1) return;
      const previous = currentFrameIndexRef.current;
      const fromFrame = frames[previous] ?? null;
      cachedIndexRef.current = idx;
      currentFrameIndexRef.current = idx;
      activeFrameIdRef.current = frames[idx]?.id ?? null;
      setCurrentFrameIndex(idx);
      moveToFrame(idx, true, {
        animate: idx !== previous,
        fromFrame,
        stepDirection: idx >= previous ? 1 : -1,
      });
    },
    [frameManager, moveToFrame],
  );

  const moveFrame = useCallback(
    (id: string, before: string | null) => {
      if (edgeless.store.readonly || id === before) return;
      const frames = frameManager.frames;
      const source = frames.findIndex((frame) => frame.id === id);
      const target =
        before === null
          ? frames.length
          : frames.findIndex((frame) => frame.id === before);
      if (
        source < 0 ||
        target < 0 ||
        target === source ||
        target === source + 1
      ) {
        return;
      }

      const activeFrameId = frames[currentFrameIndexRef.current]?.id;
      edgeless.store.captureSync();
      frameManager.refreshLegacyFrameOrder();
      const neighbours = frameManager.frames.filter((frame) => frame.id !== id);
      const insertion =
        before === null
          ? neighbours.length
          : neighbours.findIndex((frame) => frame.id === before);
      std.get(EdgelessCRUDIdentifier).updateElement(id, {
        presentationIndex: generateKeyBetweenV2(
          neighbours[insertion - 1]?.props.presentationIndex || null,
          neighbours[insertion]?.props.presentationIndex || null,
        ),
      });
      frameManager.syncSlideNumberElements();
      edgeless.store.captureSync();

      if (activeFrameId) {
        const nextActiveIndex = frameManager.frames.findIndex(
          (frame) => frame.id === activeFrameId,
        );
        if (nextActiveIndex !== -1) {
          cachedIndexRef.current = nextActiveIndex;
          currentFrameIndexRef.current = nextActiveIndex;
          setCurrentFrameIndex(nextActiveIndex);
        }
      }
      bumpRevision((v) => v + 1);
    },
    [edgeless.store, frameManager, std],
  );

  useEffect(() => {
    let fullscreenTimer: ReturnType<typeof setTimeout> | undefined;
    let resizeRaf: number | null = null;

    const disposeToolEffect = effect(() => {
      const currentToolOption = gfx.tool.currentToolOption$.value;
      if (currentToolOption?.toolType !== PresentTool) {
        const tempReturnTool = (
          currentToolOption?.options as { returnToTool?: string } | undefined
        )?.returnToTool;
        if (tempReturnTool !== PresentTool.toolName) {
          initializedPresentToolRef.current = false;
          lastHandledToolOptionRef.current = null;
        }
        return;
      }
      if (currentToolOption === lastHandledToolOptionRef.current) {
        return;
      }
      lastHandledToolOptionRef.current = currentToolOption;

      const opts = currentToolOption.options as
        ToolOptions<PresentTool> | undefined;
      const isInitialEntry = !initializedPresentToolRef.current;
      initializedPresentToolRef.current = true;

      if (opts?.restoredAfterPan) {
        const currentTool = gfx.tool.currentTool$.peek();
        if (currentTool?.activatedOption) {
          currentTool.activatedOption.restoredAfterPan = false;
        }
        const frames = frameManager.frames;
        if (frames.length > 0) {
          const preservedIdx = activeFrameIdRef.current
            ? frames.findIndex((f) => f.id === activeFrameIdRef.current)
            : -1;
          const clampedIdx =
            preservedIdx !== -1
              ? preservedIdx
              : clamp(currentFrameIndexRef.current, 0, frames.length - 1);
          cachedIndexRef.current = clampedIdx;
          currentFrameIndexRef.current = clampedIdx;
          activeFrameIdRef.current = frames[clampedIdx]?.id ?? null;
          setCurrentFrameIndex(clampedIdx);
        }
        return;
      }

      if (isInitialEntry) {
        if (!document.fullscreenElement) {
          toggleFullScreen();
        } else {
          fullScreenModeRef.current = true;
        }
      } else if (document.fullscreenElement) {
        fullScreenModeRef.current = true;
      }

      const frames = frameManager.frames;
      const allHidden =
        frames.length > 0 && frames.every((f) => f.props.hidden === true);
      let nextIndex = currentFrameIndexRef.current;
      if (opts?.startFrameId) {
        const idx = frames.findIndex((f) => f.id === opts.startFrameId);
        if (idx !== -1) nextIndex = idx;
      } else if (isInitialEntry) {
        const selected = gfx.selection.selectedElements[0];
        if (selected && isFrameBlock(selected)) {
          const idx = frames.findIndex((f) => f.id === selected.id);
          if (idx !== -1) nextIndex = idx;
        } else if (
          nextIndex < 0 ||
          nextIndex >= frames.length ||
          frames[nextIndex]?.props.hidden === true
        ) {
          const firstVisible = frames.findIndex((f) => f.props.hidden !== true);
          nextIndex = firstVisible !== -1 ? firstVisible : 0;
        }
      } else if (nextIndex < 0 || nextIndex >= frames.length) {
        nextIndex = 0;
      }
      if (allHidden) {
        editorToast(
          edgeless.host,
          editorMessage(
            "com.myoxus.editor.presentation.all-hidden-fallback",
            "All slides are hidden. Showing all slides in order.",
          ),
          4000,
        );
      }
      cachedIndexRef.current = nextIndex;
      currentFrameIndexRef.current = nextIndex;
      activeFrameIdRef.current = frames[nextIndex]?.id ?? null;
      setCurrentFrameIndex(nextIndex);

      if (opts?.mode) {
        navigatorModeRef.current = opts.mode;
        setNavigatorMode(opts.mode);
      }

      if (frameManager.frames.length === 0) {
        if (!editProps.getStorage("presentNoFrameToastShown")) {
          editorToast(
            edgeless.host,
            editorMessage(
              "com.myoxus.editor.presentation.no-frame-toast",
              "The presentation requires at least 1 frame. Create a frame first.",
            ),
            5000,
          );
          editProps.setStorage("presentNoFrameToastShown", true);
        }
      } else if (editProps.getStorage("presentNoFrameToastShown")) {
        editProps.setStorage("presentNoFrameToastShown", false);
      }

      moveToFrame(nextIndex, true);
    });

    const handleKeyIfPresenting =
      (action: () => void) =>
      (ctx?: {
        get?: (key: "keyboardState") => { raw?: KeyboardEvent } | undefined;
      }) => {
        if (gfx.tool.currentToolOption$.peek()?.toolType !== PresentTool) {
          return;
        }
        const rawTarget = ctx?.get?.("keyboardState")?.raw?.target ?? null;
        if (isEditableKeyboardTarget(rawTarget)) {
          return;
        }
        action();
      };
    const disposeHotkeys = edgeless.bindHotKey(
      {
        ArrowLeft: handleKeyIfPresenting(() => stepFrame(-1)),
        ArrowRight: handleKeyIfPresenting(() => stepFrame(1)),
        Escape: handleKeyIfPresenting(() => {
          if (
            notesOpenRef.current ||
            frameMenuShowRef.current ||
            settingMenuShowRef.current
          ) {
            if (notesOpenRef.current) setNotesOpen(false);
            if (frameMenuShowRef.current) setFrameMenuShow(false);
            if (settingMenuShowRef.current) setSettingMenuShow(false);
            return;
          }
          exitPresentation();
        }),
      },
      { global: true },
    );

    const sizeSub = gfx.viewport.sizeUpdated?.subscribe?.(() => {
      if (gfx.tool.currentToolOption$.peek()?.toolType !== PresentTool) return;
      transitionControllerRef.current?.cancel();
      if (resizeRaf !== null) cancelAnimationFrame(resizeRaf);
      resizeRaf = requestAnimationFrame(() => {
        resizeRaf = null;
        if (gfx.tool.currentToolOption$.peek()?.toolType !== PresentTool) {
          return;
        }
        moveToFrame(currentFrameIndexRef.current, true);
      });
    });

    const settingSub = slots.navigatorSettingUpdated.subscribe(
      ({ fillScreen, blackBackground: nextBg, hideToolbar: nextHide }) => {
        if (fillScreen !== undefined) {
          const nextMode: NavigatorMode = fillScreen ? "fill" : "fit";
          const modeChanged = navigatorModeRef.current !== nextMode;
          navigatorModeRef.current = nextMode;
          setNavigatorMode(nextMode);
          if (
            modeChanged &&
            gfx.tool.currentToolOption$.peek()?.toolType === PresentTool
          ) {
            moveToFrame(currentFrameIndexRef.current, true);
          }
        }
        if (nextBg !== undefined) {
          setBlackBackground(nextBg);
        }
        if (nextHide !== undefined) {
          setHideToolbar(nextHide);
        }
      },
    );

    let effectDisposed = false;
    const clampAndRefresh = () => {
      if (effectDisposed) return;
      const currentFrames = frameManager.frames;
      if (currentFrames.length === 0) {
        setNotesOpen(false);
        setFrameMenuShow(false);
        const hadActive = activeFrameIdRef.current !== null;
        if (
          currentFrameIndexRef.current !== 0 ||
          cachedIndexRef.current !== 0 ||
          hadActive
        ) {
          currentFrameIndexRef.current = 0;
          cachedIndexRef.current = 0;
          activeFrameIdRef.current = null;
          setCurrentFrameIndex(0);
          slots.navigatorFrameChanged.next(
            undefined as unknown as FrameBlockModel,
          );
        }
      } else {
        const activeId = activeFrameIdRef.current;
        const preservedIdx = activeId
          ? currentFrames.findIndex((frame) => frame.id === activeId)
          : -1;
        if (preservedIdx !== -1) {
          // Always sync React state with the surviving slide's index; gating on
          // refs mutated during render would leave `currentFrameIndex` stale if
          // a subsequent slide is added after an earlier slide was deleted.
          currentFrameIndexRef.current = preservedIdx;
          cachedIndexRef.current = preservedIdx;
          setCurrentFrameIndex(preservedIdx);
        } else {
          const nextIdx = findNearestVisibleFrameIndex(
            currentFrames,
            clamp(currentFrameIndexRef.current, 0, currentFrames.length - 1),
          );
          const nextFrame = currentFrames[nextIdx];
          currentFrameIndexRef.current = nextIdx;
          cachedIndexRef.current = nextIdx;
          activeFrameIdRef.current = nextFrame?.id ?? null;
          setCurrentFrameIndex(nextIdx);
          const currentToolOpt = gfx.tool.currentToolOption$.peek();
          if (nextFrame && currentToolOpt?.toolType === PresentTool) {
            moveToFrame(nextIdx, true, { animate: false });
          } else if (nextFrame && isPresentingToolOption(currentToolOpt)) {
            slots.navigatorFrameChanged.next(nextFrame);
          }
        }
      }
      bumpRevision((v) => v + 1);
    };

    const blockSub = edgeless.store.slots.blockUpdated.subscribe((event) => {
      clampAndRefresh();
      if (event?.type === "delete") {
        // Store._onBlockRemoved emits blockUpdated("delete") synchronously
        // before removing the block from `_blocks.value`, so re-clamp after
        // deletion settles.
        queueMicrotask(clampAndRefresh);
      }
    });

    const i18n = std.getOptional(EditorI18nProvider);
    const disposeLocale = i18n
      ? effect(() => {
          void i18n.locale$.value;
          bumpRevision((v) => v + 1);
        })
      : undefined;

    const onFullscreenChange = () => {
      transitionControllerRef.current?.cancel();
      clearTimeout(fullscreenTimer);
      setFullscreenActive(Boolean(document.fullscreenElement));
      if (document.fullscreenElement) {
        fullscreenTimer = setTimeout(() => {
          const idx = cachedIndexRef.current;
          currentFrameIndexRef.current = idx;
          setCurrentFrameIndex(idx);
          moveToFrame(idx, true);
        }, 400);
      } else if (
        isPresentingToolOption(gfx.tool.currentToolOption$.peek()) &&
        fullScreenModeRef.current
      ) {
        exitPresentation();
      } else {
        fullscreenTimer = setTimeout(
          () => moveToFrame(currentFrameIndexRef.current, true),
          400,
        );
      }
      slots.fullScreenToggled.next();
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);

    return () => {
      effectDisposed = true;
      clearTimeout(fullscreenTimer);
      if (resizeRaf !== null) cancelAnimationFrame(resizeRaf);
      transitionControllerRef.current?.cancel();
      disposeToolEffect();
      disposeHotkeys();
      sizeSub?.unsubscribe?.();
      settingSub.unsubscribe();
      blockSub.unsubscribe();
      disposeLocale?.();
      document.removeEventListener("fullscreenchange", onFullscreenChange);
    };
  }, [
    edgeless,
    editProps,
    exitPresentation,
    frameManager,
    gfx,
    moveToFrame,
    setFrameMenuShow,
    setNotesOpen,
    setSettingMenuShow,
    slots,
    std,
    stepFrame,
    toggleFullScreen,
  ]);

  const frames = frameManager.frames;
  const activeFrameIdx =
    activeFrameIdRef.current !== null
      ? frames.findIndex((frame) => frame.id === activeFrameIdRef.current)
      : -1;
  const safeIndex =
    frames.length === 0
      ? 0
      : activeFrameIdx !== -1
        ? activeFrameIdx
        : clamp(currentFrameIndex, 0, frames.length - 1);
  currentFrameIndexRef.current = safeIndex;
  const currentFrame = frames[safeIndex];
  const readonly = edgeless.store.readonly;

  const notesYText = currentFrame?.props.notes?.yText;
  const titleYText = currentFrame?.props.title?.yText;
  useEffect(() => {
    const onTextChange = () => bumpRevision((v) => v + 1);
    notesYText?.observe(onTextChange);
    titleYText?.observe(onTextChange);
    return () => {
      notesYText?.unobserve(onTextChange);
      titleYText?.unobserve(onTextChange);
    };
  }, [notesYText, titleYText]);

  const visibleFrames = frames.filter((f) => f.props.hidden !== true);
  const isCurrentHidden = currentFrame?.props.hidden === true;
  const visiblePosition =
    currentFrame && !isCurrentHidden
      ? visibleFrames.findIndex((f) => f.id === currentFrame.id) + 1
      : 0;
  const count =
    frames.length === 0
      ? "0 / 0"
      : visibleFrames.length > 0 && visiblePosition > 0
        ? `${visiblePosition} / ${visibleFrames.length}`
        : `${safeIndex + 1} / ${frames.length}`;
  const currentNotes = currentFrame?.props.notes?.toString() ?? "";

  const title =
    currentFrame?.props.title.toString() ||
    resolveText(
      editorMessage("com.myoxus.editor.presentation.no-frame", "No frame"),
    );

  const frameOrderLabel = resolveText(
    editorMessage("com.myoxus.editor.presentation.frame-order", "Frame order"),
  );
  const settingsLabel = resolveText(
    editorMessage("com.myoxus.sidebar.outline.settings", "Settings"),
  );
  const speakerNotesLabel = resolveText(
    editorMessage("com.myoxus.sidebar.frame.speaker-notes", "Speaker notes"),
  );
  const speakerNotesEmptyLabel = resolveText(
    editorMessage(
      "com.myoxus.sidebar.frame.speaker-notes.empty",
      "No speaker notes for this slide.",
    ),
  );
  const hiddenBadgeLabel = resolveText(
    editorMessage("com.myoxus.sidebar.frame.hidden-badge", "Hidden"),
  );

  const frameOrderPopover: EditorCanvasPopoverControls = {
    opened: frameMenuShow,
    onClose: () => setFrameMenuShow(false),
    position: "top",
    offset: 16,
    label: frameOrderLabel,
    trigger: {
      action: {
        id: "presentation-frame-order",
        icon: "LayerIcon",
        label: frameOrderLabel,
        disabled: frames.length === 0,
        run: () => {
          if (frames.length === 0) return;
          setFrameMenuShow(!frameMenuShow);
        },
      },
      expanded: frameMenuShow,
    },
    content: {
      kind: "frame-order",
      controls: {
        items: frames.map((item) => ({
          id: item.id,
          title: item.props.title.toString(),
          hidden: item.props.hidden === true,
        })),
        activeId: currentFrame?.id,
        embedded: false,
        readonly,
        move: moveFrame,
        select: jumpToFrame,
      },
    },
  };

  const settingsPopover: EditorCanvasPopoverControls = {
    opened: settingMenuShow,
    onClose: () => setSettingMenuShow(false),
    position: "top",
    offset: 16,
    label: settingsLabel,
    trigger: {
      action: {
        id: "presentation-settings",
        icon: "SettingsIcon",
        label: settingsLabel,
        disabled: false,
        run: () => setSettingMenuShow(!settingMenuShow),
      },
      expanded: settingMenuShow,
    },
    content: {
      kind: "menu",
      controls: {
        actions: [
          {
            id: "presentation-settings-label",
            label: resolveText(
              editorMessage(
                "com.myoxus.sidebar.frame.playback-settings",
                "Playback Settings",
              ),
            ),
            disabled: false,
          },
          {
            id: "presentation-fill-screen",
            label: resolveText(
              editorMessage(
                "com.myoxus.sidebar.frame.fill-screen",
                "Fill screen",
              ),
            ),
            disabled: false,
            control: {
              type: "toggle",
              checked: navigatorMode === "fill",
              change: handleFillScreenChange,
            },
          },
          {
            id: "presentation-dark-background",
            label: resolveText(
              editorMessage(
                "com.myoxus.sidebar.frame.dark-background",
                "Black background",
              ),
            ),
            disabled: false,
            control: {
              type: "toggle",
              checked: blackBackground,
              change: handleBlackBackgroundChange,
            },
          },
          {
            id: "presentation-hide-toolbar",
            label: resolveText(
              editorMessage(
                "com.myoxus.sidebar.frame.hide-toolbar",
                "Hide toolbar",
              ),
            ),
            disabled: false,
            control: {
              type: "toggle",
              checked: hideToolbar,
              change: handleHideToolbarChange,
            },
          },
        ],
      },
    },
  };

  return (
    <Group wrap="nowrap" gap="xs" align="center">
      <EditorCanvasTool
        action={{
          id: "presentation-previous",
          icon: "StartPointArrowIcon",
          label: resolveText(
            editorMessage(
              "com.myoxus.editor.presentation.previous",
              "Previous",
            ),
          ),
          disabled: false,
          run: () => stepFrame(-1),
        }}
      />
      <Button
        variant="plain"
        size="compact-sm"
        onClick={() => moveToFrame(safeIndex, true)}
      >
        <Group wrap="nowrap" gap="xs" align="center">
          <MyoxusText
            component="span"
            typographySlot="body-small"
            truncate
            maw="8.75rem"
            data-testid="presentation-frame-title"
          >
            {title}
          </MyoxusText>
          <MyoxusText
            component="span"
            tone="secondary"
            typographySlot="dense-label"
            data-testid="presentation-frame-count"
          >
            {count}
          </MyoxusText>
          {isCurrentHidden ? (
            <Badge
              tone="neutral"
              data-testid="presentation-current-hidden-badge"
            >
              {hiddenBadgeLabel}
            </Badge>
          ) : null}
        </Group>
      </Button>
      <EditorCanvasTool
        action={{
          id: "presentation-next",
          icon: "EndPointArrowIcon",
          label: resolveText(
            editorMessage("com.myoxus.editor.presentation.next", "Next"),
          ),
          disabled: false,
          run: () => stepFrame(1),
        }}
      />
      <Divider orientation="vertical" />
      <Group wrap="nowrap" gap="xs" align="center">
        <Popover
          opened={notesOpen}
          onChange={setNotesOpen}
          position="top"
          offset={16}
          contentMeasure="compact"
          fitViewport
          withRoles={false}
          withinPortal={false}
          closeOnClickOutside={false}
        >
          <PopoverTarget>
            <span>
              <EditorCanvasTool
                action={{
                  id: "presentation-speaker-notes",
                  icon: "FileTextIcon",
                  label: speakerNotesLabel,
                  active: notesOpen,
                  disabled: frames.length === 0,
                  run: () => setNotesOpen((open) => !open),
                }}
              />
            </span>
          </PopoverTarget>
          <PopoverContent
            onPointerDown={(event) => event.stopPropagation()}
            onMouseDown={(event) => event.stopPropagation()}
            onClick={(event) => event.stopPropagation()}
            onWheel={(event) => event.stopPropagation()}
          >
            <Stack data-testid="presentation-speaker-notes-overlay">
              <Group justify="space-between" wrap="nowrap">
                <MyoxusText
                  component="span"
                  typographySlot="caption"
                  tone="secondary"
                >
                  {speakerNotesLabel}
                </MyoxusText>
                <MyoxusText
                  component="span"
                  typographySlot="caption"
                  tone="tertiary"
                  truncate
                >
                  {title}
                </MyoxusText>
              </Group>
              <Scrollable.Root>
                <Scrollable.Viewport autosize maxHeight="selector">
                  <MyoxusText
                    typographySlot="body-small"
                    tone={currentNotes.trim() ? undefined : "secondary"}
                    preserveWhitespace={Boolean(currentNotes.trim())}
                    data-testid="presentation-speaker-notes-body"
                  >
                    {currentNotes.trim()
                      ? currentNotes
                      : speakerNotesEmptyLabel}
                  </MyoxusText>
                </Scrollable.Viewport>
              </Scrollable.Root>
            </Stack>
          </PopoverContent>
        </Popover>
        <EditorCanvasTool
          action={{
            id: "presentation-fullscreen",
            icon: fullscreenActive ? "ExpandCloseIcon" : "ExpandFullIcon",
            label: resolveText(
              editorMessage(
                "com.myoxus.workbench.split-view-menu.full-screen",
                "Full screen",
              ),
            ),
            active: fullscreenActive,
            disabled: false,
            run: toggleFullScreen,
          }}
        />
        <EditorCanvasPopover
          controls={frameOrderPopover}
          withinPortal={false}
        />
        <EditorCanvasPopover controls={settingsPopover} withinPortal={false} />
      </Group>
      <Divider orientation="vertical" />
      <EditorCanvasTool
        action={{
          id: "presentation-stop",
          icon: "StopAiIcon",
          label: resolveText(
            editorMessage("com.myoxus.peek-view-controls.close", "Close"),
          ),
          disabled: false,
          run: exitPresentation,
        }}
      />
    </Group>
  );
}
