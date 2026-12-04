// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  autoPlacement,
  autoUpdate,
  computePosition,
  limitShift,
  offset,
  shift,
  size,
} from "@floating-ui/dom";
import { popoverViewportMiddlewares } from "@myoxus/ui-facade";
import { effect, signal } from "@preact/signals-core";
import {
  Bound,
  getCommonBoundWithRotation,
} from "@virgultum/editor/global/gfx";
import type { RootBlockModel } from "@virgultum/editor/model";
import { requestConnectedFrame } from "@virgultum/editor/shared/utils";
import { NativeEditorWidget, WidgetViewExtension } from "@virgultum/editor/std";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { createElement, type ReactNode } from "react";

import type { AIItemGroupConfig } from "../conversation/types";
import { CopilotTool } from "../tool/copilot-tool";
import { AIPanelControllerIdentifier } from "../widgets/ai-panel/controller";
import { filterAIItemGroup } from "../widgets/ai-panel/utils";
import { AIActionMenu } from "../widgets/ai-panel/view";
import { NativeAIWidgetUI } from "../widgets/native-ui";
import { buildActionGroupsForScope } from "./action-catalog";
import { buildDefaultPanelConfig } from "./action-runner";
import { extractSelectedContent } from "./editor-context";
import { AIProvider } from "./runtime";

export const MYOXUS_EDGELESS_COPILOT_WIDGET = "myoxus-edgeless-copilot-widget";

interface ViewportBox {
  x: number;
  y: number;
  width: number;
  height: number;
}

const FLOATING_PADDING = { top: 10, right: 10, bottom: 150, left: 10 };

/**
 * Signal-driven Edgeless Copilot dock overlay.
 *
 * Mounts its action menu directly through NativeAIWidgetUI into a plain overlay
 * div (without registering a custom element), tracking CopilotTool selection
 * bounds and anchoring to AIPanelController when open.
 */
export class EdgelessCopilotDock extends NativeEditorWidget<RootBlockModel> {
  readonly anchorBox = document.createElement("div");

  private readonly visible$ = signal(false);
  private readonly box$ = signal<ViewportBox>({
    x: 0,
    y: 0,
    width: 0,
    height: 0,
  });
  private readonly menuVisible$ = signal(true);

  private modelBound = new DOMRect();
  private menuLayer: HTMLDivElement | null = null;
  private disposePortal: (() => void) | null = null;
  private stopFloating: (() => void) | null = null;
  private detachOutside: (() => void) | null = null;
  private groups: AIItemGroupConfig[] = [];

  get gfx() {
    return this.std.get(GfxControllerIdentifier);
  }

  get selectionModelRect(): DOMRect {
    return this.modelBound;
  }

  get selectionRect(): ViewportBox {
    return this.box$.value;
  }

  get visible(): boolean {
    const rect = this.box$.value;
    return this.visible$.value && rect.width > 0 && rect.height > 0;
  }

  set visible(next: boolean) {
    this.visible$.value = next;
  }

  override connectedCallback(): void {
    super.connectedCallback();
    this.anchorBox.dataset.myoxusCopilotSelection = "true";
    this.anchorBox.style.position = "absolute";
    this.anchorBox.style.pointerEvents = "none";
    this.anchorBox.style.display = "none";
    this.append(this.anchorBox);

    this.disposables.add(
      effect(() => {
        const rect = this.box$.value;
        const show = this.visible$.value && rect.width > 0 && rect.height > 0;
        this.anchorBox.style.display = show ? "block" : "none";
        if (show) {
          this.anchorBox.style.transform = `translate(${rect.x}px, ${rect.y}px)`;
          this.anchorBox.style.width = `${rect.width}px`;
          this.anchorBox.style.height = `${rect.height}px`;
        }
      }),
    );

    const tool = this.gfx.tool.get(CopilotTool);
    if (tool) {
      const sub = tool.draggingAreaUpdated.subscribe((completed) => {
        this.syncFromCopilotTool(tool);
        if (completed) {
          this.openDock(tool);
        }
      });
      this.disposables.add(() => sub.unsubscribe());
    }

    this.disposables.add(
      this.gfx.viewport.viewportUpdated.subscribe(() => {
        if (!this.visible$.value) return;
        const activeTool = this.gfx.tool.get(CopilotTool);
        if (activeTool) this.syncFromCopilotTool(activeTool);
      }),
    );
  }

  override disconnectedCallback(): void {
    this.closeDock();
    super.disconnectedCallback();
  }

  private syncFromCopilotTool(tool: CopilotTool): void {
    const selected = tool.selectedElements;
    const area =
      selected.length > 0
        ? getCommonBoundWithRotation(selected)
        : new Bound(
            tool.area.x,
            tool.area.y,
            tool.area.width,
            tool.area.height,
          );

    this.modelBound = new DOMRect(area.x, area.y, area.w, area.h);
    const [vx, vy] = this.gfx.viewport.toViewCoord(area.x, area.y);
    const zoom = this.gfx.viewport.zoom;
    this.box$.value = {
      x: vx,
      y: vy,
      width: Math.max(area.w * zoom, 1),
      height: Math.max(area.h * zoom, 1),
    };
    this.visible$.value = area.w > 0 && area.h > 0;
  }

  private openDock(tool: CopilotTool): void {
    requestConnectedFrame(() => {
      if (!this.anchorBox.isConnected) return;
      const panel = this.std.getOptional(AIPanelControllerIdentifier);
      if (!panel) return;

      this.groups = filterAIItemGroup(
        this.host,
        buildActionGroupsForScope("canvas", this.anchorBox),
      );
      panel.config = {
        ...buildDefaultPanelConfig(this.host),
        generateAnswer: ({ finish, input }) => {
          finish("success");
          panel.hide();
          this.closeDock();
          void extractSelectedContent(this.host)
            .then((context) => {
              AIProvider.slots.requestSendWithChat.next({
                input,
                context,
                host: this.host,
              });
            })
            .catch(console.error);
        },
        inputCallback: (text) => {
          this.menuVisible$.value = !text;
        },
        hideCallback: () => {
          this.closeDock();
          tool.abort();
        },
      };
      panel.setState("input", this.anchorBox);
      this.mountMenuOverlay(panel.element);
    });
  }

  private mountMenuOverlay(referenceEl: HTMLElement): void {
    this.unmountMenuOverlay();
    const mountUI = this.std.getOptional(NativeAIWidgetUI);
    if (!mountUI) return;

    const layer = document.createElement("div");
    layer.dataset.myoxusCopilotDockMenu = "true";
    layer.style.position = "fixed";
    layer.style.zIndex = "var(--myoxus-z-index-popover)";
    document.body.append(layer);
    this.menuLayer = layer;
    this.menuVisible$.value = true;

    const viewSignal = signal<ReactNode>(null);
    const stopSync = effect(() => {
      layer.style.visibility = this.menuVisible$.value ? "visible" : "hidden";
      viewSignal.value = createElement(AIActionMenu, {
        host: this.host,
        groups: this.groups,
        onChoose: () => this.unmountMenuOverlay(),
      });
    });

    const unmountPortal = mountUI(layer, viewSignal);
    this.disposePortal = () => {
      stopSync();
      unmountPortal();
    };

    const updatePos = () => {
      if (!layer.isConnected || !referenceEl.isConnected) return;
      void computePosition(referenceEl, layer, {
        strategy: "fixed",
        placement: "bottom-start",
        middleware: [
          offset(8),
          autoPlacement({ allowedPlacements: ["bottom-start", "top-start"] }),
          shift({ limiter: limitShift(), padding: FLOATING_PADDING }),
          size({
            ...popoverViewportMiddlewares.size,
            padding: FLOATING_PADDING,
          }),
        ],
      }).then(({ x, y }) => {
        if (!layer.isConnected) return;
        layer.style.left = `${x}px`;
        layer.style.top = `${y}px`;
      });
    };

    this.stopFloating = autoUpdate(referenceEl, layer, updatePos);

    const onOutside = (evt: PointerEvent) => {
      const target = evt.target as Node | null;
      if (!target) return;
      const targetElement =
        target instanceof Element ? target : target.parentElement;
      if (
        layer.contains(target) ||
        referenceEl.contains(target) ||
        Boolean(targetElement?.closest("[data-myoxus-ai-action-submenu]"))
      ) {
        return;
      }
      this.closeDock();
    };
    document.addEventListener("pointerdown", onOutside, true);
    this.detachOutside = () =>
      document.removeEventListener("pointerdown", onOutside, true);
  }

  private unmountMenuOverlay(): void {
    this.detachOutside?.();
    this.detachOutside = null;
    this.stopFloating?.();
    this.stopFloating = null;
    this.disposePortal?.();
    this.disposePortal = null;
    this.menuLayer?.remove();
    this.menuLayer = null;
  }

  closeDock(): void {
    this.unmountMenuOverlay();
    this.visible$.value = false;
  }
}

export { EdgelessCopilotDock as EdgelessCopilotWidget };

export const edgelessCopilotWidget = WidgetViewExtension(
  "myoxus:page",
  MYOXUS_EDGELESS_COPILOT_WIDGET,
  MYOXUS_EDGELESS_COPILOT_WIDGET,
);
