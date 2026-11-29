// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DocMode } from "@virgultum/editor/model";
import type { BlockComponent } from "@virgultum/editor/std";
import type { Block, BlockModel } from "@virgultum/editor/store";
import type { ReactNode } from "react";

export type PeekViewElement = HTMLElement | BlockComponent | BlockModel | Block;

export type PeekViewModalMode = "fit" | "full" | "max";

export type PeekViewAnimationState =
  "idle" | "entering" | "entered" | "exiting" | "exited";

export interface DocPeekRef {
  readonly docId: string;
  readonly workspaceId?: string;
  readonly mode?: DocMode;
  readonly blockIds?: string[];
  readonly elementIds?: string[];
}

export interface ImagePreviewSlide {
  readonly index: number;
  readonly url: string;
  readonly caption?: string;
  readonly previous?: () => void;
  readonly next?: () => void;
  readonly onDelete?: () => void;
}

export interface ImageListPeekData {
  readonly image: ImagePreviewSlide;
  readonly total: number;
}

export interface PeekViewElementTarget {
  readonly element?: PeekViewElement;
  readonly docRef?: DocPeekRef;
  readonly mode?: DocMode;
  readonly blockIds?: string[];
  readonly elementIds?: string[];
  readonly purpose?: "default" | "reading";
  readonly target?: HTMLElement;
}

export interface PeekViewDocTarget {
  readonly type?: "doc";
  readonly docRef: DocPeekRef;
  readonly element?: PeekViewElement;
  readonly mode?: DocMode;
  readonly blockIds?: string[];
  readonly elementIds?: string[];
  readonly purpose?: "default" | "reading";
  readonly target?: HTMLElement;
}

export interface PeekViewImageListTarget {
  readonly type: "image-list";
  readonly data: ImageListPeekData;
  readonly target?: HTMLElement;
}

export interface PeekViewCustomTarget {
  readonly type: "custom";
  readonly template: ReactNode;
  readonly controls?: ReactNode;
  readonly mode?: PeekViewModalMode;
  readonly target?: HTMLElement;
}

export type PeekViewTarget =
  | PeekViewElementTarget
  | PeekViewDocTarget
  | PeekViewImageListTarget
  | PeekViewCustomTarget;

export interface ActivePeekView {
  readonly id: number;
  readonly info: PeekViewTarget;
  readonly targetElement: HTMLElement | null;
}

export interface PeekViewVisibility {
  readonly value: boolean;
  readonly reason?: string;
}
