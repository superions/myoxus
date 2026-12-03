import { LiveData } from "@myoxus/infra";
import { createContext, useContext } from "react";

import type { View } from "../../entities/view";

export type DraggingOverViewState = {
  view: View;
  index: number;
  edge: "left" | "right";
} | null;

export type DraggingViewState = {
  view: View;
  index: number;
} | null;

export type ResizingViewState = {
  view: View;
  index: number;
} | null;

export type DraggingOverResizeHandleState = {
  viewId: string;
  edge: "left" | "right";
} | null;

export interface SplitViewState {
  readonly draggingOverView$: LiveData<DraggingOverViewState>;
  readonly draggingView$: LiveData<DraggingViewState>;
  readonly resizingView$: LiveData<ResizingViewState>;
  readonly draggingOverResizeHandle$: LiveData<DraggingOverResizeHandleState>;
}

/** Creates scoped transient drag/resize state for a `SplitView` instance. */
export function createSplitViewState(): SplitViewState {
  return {
    draggingOverView$: new LiveData<DraggingOverViewState>(null),
    draggingView$: new LiveData<DraggingViewState>(null),
    resizingView$: new LiveData<ResizingViewState>(null),
    draggingOverResizeHandle$: new LiveData<DraggingOverResizeHandleState>(
      null,
    ),
  };
}

const fallbackSplitViewState = createSplitViewState();

export const SplitViewStateContext = createContext<SplitViewState>(
  fallbackSplitViewState,
);

export function useSplitViewState(): SplitViewState {
  return useContext(SplitViewStateContext);
}
