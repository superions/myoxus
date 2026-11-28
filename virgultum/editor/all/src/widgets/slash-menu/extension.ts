// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  ViewExtensionProvider,
  type ViewExtensionContext,
} from "@virgultum/core/extensions";

import { MYOXUS_SLASH_MENU_WIDGET } from "./slash-catalog.js";
import { registerSlashMenuWidget, SlashMenuExtension } from "./slash-host.js";

/** Registers the desktop slash-menu widget and its default command catalog. */
export class SlashMenuViewExtension extends ViewExtensionProvider {
  override name = MYOXUS_SLASH_MENU_WIDGET;
  override effect(): void {
    super.effect();
    registerSlashMenuWidget();
  }
  override setup(context: ViewExtensionContext): void {
    super.setup(context);
    if (!this.isMobile(context.scope)) context.register(SlashMenuExtension);
  }
}
