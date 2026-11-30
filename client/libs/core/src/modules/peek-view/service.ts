// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Entity, LiveData, Service } from "@myoxus/infra";

import type { WorkbenchService } from "../workbench";
import type { WorkspaceService } from "../workspace";
import type {
  ActivePeekView,
  DocPeekRef,
  PeekViewTarget,
  PeekViewVisibility,
} from "./contracts";

function extractAnchorElement(target: PeekViewTarget): HTMLElement | null {
  if ("target" in target && target.target instanceof HTMLElement) {
    return target.target;
  }
  if ("element" in target && target.element instanceof HTMLElement) {
    return target.element;
  }
  return null;
}

function isReadingTarget(target: PeekViewTarget): boolean {
  return "purpose" in target && target.purpose === "reading";
}

function extractPromotableDocRef(
  target: PeekViewTarget,
  currentWorkspaceId?: string,
): DocPeekRef | null {
  if ("type" in target && target.type && target.type !== "doc") {
    return null;
  }
  if (isReadingTarget(target)) {
    return null;
  }
  if ("docRef" in target && target.docRef) {
    if (
      target.docRef.workspaceId !== undefined &&
      target.docRef.workspaceId !== currentWorkspaceId
    ) {
      return null;
    }
    return {
      ...target.docRef,
      mode: ("mode" in target ? target.mode : undefined) ?? target.docRef.mode,
      blockIds:
        ("blockIds" in target ? target.blockIds : undefined) ??
        target.docRef.blockIds,
      elementIds:
        ("elementIds" in target ? target.elementIds : undefined) ??
        target.docRef.elementIds,
      xywh: ("xywh" in target ? target.xywh : undefined) ?? target.docRef.xywh,
    };
  }
  return null;
}

/**
 * Coordinates the single active workspace peek overlay, lifecycle promise,
 * editable-peek auto-promotion into the workbench, and optional abort-signal
 * cancellation.
 */
export class PeekViewEntity extends Entity {
  private sequence = 0;
  private pendingResolve: (() => void) | null = null;
  private abortCleanup: (() => void) | null = null;

  readonly active$ = new LiveData<ActivePeekView | null>(null);
  readonly show$ = new LiveData<PeekViewVisibility>({
    value: false,
    animation: true,
  });

  constructor(
    private readonly workbenchService?: WorkbenchService,
    private readonly workspaceService?: WorkspaceService,
  ) {
    super();
  }

  open(target: PeekViewTarget, abortSignal?: AbortSignal): Promise<void> {
    if (abortSignal?.aborted) {
      return Promise.resolve();
    }

    const previous = this.active$.value;
    // Preserve ordinary Peek replacement by promoting an already-open editable
    // same-workspace doc peek into the Workbench, while never promoting into
    // or out of the read-only reader.
    if (
      previous &&
      this.show$.value.value &&
      !isReadingTarget(target) &&
      this.workbenchService
    ) {
      const promotable = extractPromotableDocRef(
        previous.info,
        this.workspaceService?.workspace.id,
      );
      if (promotable) {
        this.workbenchService.workbench.openDoc(promotable);
      }
    }

    if (this.pendingResolve) {
      this.finishPending();
    }

    const id = ++this.sequence;
    const active: ActivePeekView = {
      id,
      info: target,
      targetElement: extractAnchorElement(target),
    };

    this.active$.next(active);
    this.show$.next({ value: true, animation: true });

    return new Promise<void>((resolve) => {
      this.pendingResolve = resolve;
      if (abortSignal) {
        const handleAbort = () => {
          if (this.active$.value?.id === id) {
            this.close("abort");
          }
        };
        abortSignal.addEventListener("abort", handleAbort, { once: true });
        this.abortCleanup = () =>
          abortSignal.removeEventListener("abort", handleAbort);
      }
    });
  }

  close(reasonOrAnimation?: string | boolean) {
    if (!this.show$.value.value && !this.active$.value) {
      return;
    }
    const animation =
      typeof reasonOrAnimation === "boolean" ? reasonOrAnimation : true;
    const reason =
      typeof reasonOrAnimation === "string" ? reasonOrAnimation : undefined;
    this.show$.next({ value: false, animation, reason });
    this.finishPending();
  }

  clearActive(id?: number) {
    if (id !== undefined && this.active$.value?.id !== id) {
      return;
    }
    if (!this.show$.value.value) {
      this.active$.next(null);
    }
  }

  private finishPending() {
    this.abortCleanup?.();
    this.abortCleanup = null;
    const resolve = this.pendingResolve;
    this.pendingResolve = null;
    resolve?.();
  }

  override dispose() {
    this.finishPending();
    this.active$.next(null);
    this.show$.next({ value: false, animation: false });
    super.dispose();
  }
}

export class PeekViewService extends Service {
  readonly peekView = this.framework.createEntity(PeekViewEntity);
}
