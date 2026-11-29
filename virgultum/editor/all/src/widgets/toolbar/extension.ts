// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  type ViewExtensionContext,
  ViewExtensionProvider,
} from "@virgultum/core/extensions";
import {
  NativeEditorWidget,
  TextSelection,
  WidgetViewExtension,
  editorHostSelector,
} from "@virgultum/core/runtime";
import { RANGE_SYNC_EXCLUDE_ATTR } from "@virgultum/core/runtime/inline";
import {
  EditorChromeHostIdentifier,
  type ToolbarContext,
} from "@virgultum/core/services";

import { SelectionToolbarController } from "./controller";

export const MYOXUS_TOOLBAR_WIDGET = "myoxus-toolbar-widget";

const OVERLAY_STYLES: Readonly<Partial<CSSStyleDeclaration>> = {
  pointerEvents: "none",
  position: "absolute",
  inset: "0",
  overflow: "visible",
};

/** Applies transparent full-bleed positioning to the overlay host element. */
export function prepareToolbarOverlayHost(hostElement: HTMLElement): void {
  Object.assign(hostElement.style, OVERLAY_STYLES);
  hostElement.setAttribute(RANGE_SYNC_EXCLUDE_ATTR, "true");
}

/** Projects a measured reference rect onto the overlay-local Floating-UI anchor node. */
export function positionOverlayAnchor(
  anchor: HTMLElement,
  hostOrigin: Pick<DOMRect, "left" | "top">,
  referenceRect: Pick<DOMRect, "left" | "top" | "width" | "height">,
  topInset: number,
  collapseHeight: boolean,
): void {
  anchor.style.position = "absolute";
  anchor.style.pointerEvents = "none";
  anchor.style.left = `${referenceRect.left - hostOrigin.left}px`;
  anchor.style.top = `${referenceRect.top - topInset - hostOrigin.top}px`;
  anchor.style.width = `${referenceRect.width}px`;
  anchor.style.height = `${collapseHeight ? 0 : referenceRect.height + topInset}px`;
}

/** Restores editor focus after closing a toolbar menu without stealing sibling editors or forms. */
export function restoreToolbarOwnerFocus(
  controller: SelectionToolbarController,
): void {
  const { host, std, toolbar } = controller;
  if (!host.isConnected) return;

  const ownerDoc = host.ownerDocument;
  const focused = ownerDoc.activeElement;
  const focusedEditor = focused?.closest(editorHostSelector);
  if (focusedEditor && focusedEditor !== host) return;

  const focusOutsideEditor =
    focused &&
    focused !== ownerDoc.body &&
    !host.contains(focused) &&
    !toolbar?.contains(focused);
  if (focusOutsideEditor) return;

  const activeText = std.selection.find(TextSelection);
  if (activeText) {
    std.range.syncTextSelectionToRange(activeText);
  } else {
    host.focus({ preventScroll: true });
  }
  std.event.active = true;
}

/** Computes a stable projection identity key that ignores transient cursor movements. */
export function computeToolbarProjectionKey(
  ctx: ToolbarContext,
  activeFlavour: string,
): string {
  const nonCursorSelections = ctx.std.selection.value
    .filter((entry) => entry.type !== "cursor")
    .map((entry) => entry.toJSON());
  const surfaceIds = ctx
    .getSurfaceModels()
    .map((item) => item.id)
    .join(",");
  const modelId = ctx.getCurrentModel()?.id ?? "";
  return `${activeFlavour}:${surfaceIds}:${JSON.stringify(nonCursorSelections)}:${modelId}`;
}

/**
 * Overlay widget hosted on `myoxus:page` that owns the selection toolbar
 * controller lifecycle and binds it to the React `EditorChromeHost`.
 */
export class MyoxusToolbarWidget extends NativeEditorWidget {
  readonly controller = new SelectionToolbarController(this);

  get toolbar(): HTMLElement | null {
    return this.controller.toolbar;
  }

  override connectedCallback(): void {
    super.connectedCallback();
    prepareToolbarOverlayHost(this);
    this.controller.connect();

    const chromeAdapter = this.std.getOptional(EditorChromeHostIdentifier);
    if (!chromeAdapter) return;
    const disposeMount = chromeAdapter.mountSelection(
      this,
      this.controller.controls,
    );
    this.disposables.add(disposeMount);
  }
}

export const toolbarWidget = WidgetViewExtension(
  "myoxus:page",
  MYOXUS_TOOLBAR_WIDGET,
  MYOXUS_TOOLBAR_WIDGET,
);

export class ToolbarViewExtension extends ViewExtensionProvider {
  override name = MYOXUS_TOOLBAR_WIDGET;

  override effect(): void {
    super.effect();
    if (!customElements.get(MYOXUS_TOOLBAR_WIDGET)) {
      customElements.define(MYOXUS_TOOLBAR_WIDGET, MyoxusToolbarWidget);
    }
  }

  override setup(context: ViewExtensionContext): void {
    super.setup(context);
    if (this.isMobile(context.scope)) return;
    context.register(toolbarWidget);
  }
}

declare global {
  interface HTMLElementTagNameMap {
    [MYOXUS_TOOLBAR_WIDGET]: MyoxusToolbarWidget;
  }
}
