// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  ViewExtensionProvider,
  type ViewExtensionContext,
} from "@virgultum/core/extensions";
import { MYOXUS_DRAG_HANDLE_WIDGET } from "./drop-commit.js";
import { dragHandleWidget, registerDragHandleWidget } from "./overlay-host.js";

/** Registers the desktop drag-handle FSM widget on `myoxus:page`. */
export class DragHandleViewExtension extends ViewExtensionProvider {
  override name = MYOXUS_DRAG_HANDLE_WIDGET;
  override effect() {
    super.effect();
    registerDragHandleWidget();
  }
  override setup(ctx: ViewExtensionContext) {
    super.setup(ctx);
    if (!this.isMobile(ctx.scope)) ctx.register(dragHandleWidget);
  }
}
