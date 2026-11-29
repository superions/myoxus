// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { BlockFlavourIdentifier } from "@virgultum/core/runtime";
import { ToolbarModuleExtension } from "@virgultum/core/services";
import type { ExtensionType } from "@virgultum/core/store";

import {
  canvasElementToolbarConfig,
  canvasLockedToolbarConfig,
} from "./canvas-actions";

/** Registers wildcard canvas toolbar actions and the locked-selection unlock bar. */
export const EdgelessElementToolbarExtension: ExtensionType[] = [
  ToolbarModuleExtension({
    id: BlockFlavourIdentifier("myoxus:surface:*"),
    config: canvasElementToolbarConfig,
  }),
  ToolbarModuleExtension({
    id: BlockFlavourIdentifier("myoxus:surface:locked"),
    config: canvasLockedToolbarConfig,
  }),
];
