// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

export {
  MYOXUS_DRAG_HANDLE_WIDGET,
  type DragBlockEntity,
  type DragBlockPayload,
  type DragHandleMode,
} from "./drop-commit.js";
export type { HoverBounds } from "./hit-test.js";
export {
  dragHandleWidget,
  MyoxusDragHandleWidget,
  registerDragHandleWidget,
} from "./overlay-host.js";
