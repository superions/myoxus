// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

export type {
  ActivePeekView,
  DocPeekRef,
  ImageListPeekData,
  ImagePreviewSlide,
  PeekViewAnimationState,
  PeekViewCustomTarget,
  PeekViewDocTarget,
  PeekViewElementTarget,
  PeekViewImageListTarget,
  PeekViewModalMode,
  PeekViewTarget,
  PeekViewVisibility,
} from "./contracts";
export { configurePeekViewModule } from "./module";
export { PeekViewEntity, PeekViewService } from "./service";
export { useInsidePeekView } from "./view/modal-shell";
export { PeekViewManagerModal } from "./view/peek-view-entry";
