// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Entity, LiveData, Service } from "@myoxus/infra";

import type {
  ActivePeekView,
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

/**
 * Coordinates the single active workspace peek overlay, lifecycle promise, and
 * optional abort-signal cancellation.
 */
export class PeekViewEntity extends Entity {
  private sequence = 0;
  private pendingResolve: (() => void) | null = null;
  private abortCleanup: (() => void) | null = null;

  readonly active$ = new LiveData<ActivePeekView | null>(null);
  readonly show$ = new LiveData<PeekViewVisibility>({ value: false });

  open(target: PeekViewTarget, abortSignal?: AbortSignal): Promise<void> {
    if (abortSignal?.aborted) {
      return Promise.resolve();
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
    this.show$.next({ value: true });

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

  close(reason?: string) {
    if (!this.show$.value.value && !this.active$.value) {
      return;
    }
    this.show$.next({ value: false, reason });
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
    this.show$.next({ value: false });
    super.dispose();
  }
}

export class PeekViewService extends Service {
  readonly peekView = this.framework.createEntity(PeekViewEntity);
}
