// SPDX-License-Identifier: AGPL-3.0-or-later

import { getSurfaceBlock } from "@virgultum/canvas-runtime/surface";
import { DisposableGroup } from "@virgultum/core/primitives/disposable";
import type {
  FrameBlockModel,
  MermaidBlockModel,
} from "@virgultum/core/models";
import { LifeCycleWatcher } from "@virgultum/core/runtime";
import { GfxControllerIdentifier } from "@virgultum/core/runtime/gfx";
import type { Store } from "@virgultum/core/store";

import {
  isManagedMermaidGfxRole,
  readMermaidGfxRole,
} from "../mermaid-gfx-metadata.js";
import { resolveMermaidLegacyLinkedOwner } from "./legacy-linked-owner.js";

type LocallyFilteredSurface = {
  setLocallyExcludedElementIds(ids: ReadonlySet<string>): void;
};

export function collectEmbeddedMermaidRootExclusions(store: Store) {
  const excludedElementIds = new Set<string>();
  const excludedFrameIds = new Set<string>();
  const liveNativeElementIds = new Set<string>();

  for (const block of store.getBlocksByFlavour("myoxus:mermaid")) {
    const owner = block.model as MermaidBlockModel;
    const parent = store.getParent(owner.id);
    const legacy =
      owner.childIds.length === 0
        ? resolveMermaidLegacyLinkedOwner(owner)
        : null;
    const ids = legacy?.childElementIds ?? owner.childIds;
    if (parent?.flavour === "myoxus:surface") {
      ids.forEach((id) => liveNativeElementIds.add(id));
      continue;
    }

    excludedElementIds.add(owner.id);
    ids.forEach((id) => excludedElementIds.add(id));
    if (legacy) {
      excludedElementIds.add(legacy.frame.id);
      excludedFrameIds.add(legacy.frame.id);
    }
  }

  for (const block of store.getBlocksByFlavour("myoxus:frame")) {
    if (excludedFrameIds.has(block.id)) continue;
    const frame = block.model as FrameBlockModel;
    for (const childId of frame.childIds ?? []) {
      if (!excludedElementIds.has(childId)) {
        liveNativeElementIds.add(childId);
      }
    }
  }

  // Mermaid-managed shapes/connectors that no longer belong to any live native
  // surface owner are orphans (for example from historical block replacements).
  // Keep them out of the root Edgeless canvas without mutating persisted state.
  const surface = getSurfaceBlock(store);
  for (const element of surface?.elementModels ?? []) {
    if (
      isManagedMermaidGfxRole(readMermaidGfxRole(element)) &&
      !liveNativeElementIds.has(element.id)
    ) {
      excludedElementIds.add(element.id);
    }
  }

  return excludedElementIds;
}

/**
 * Keeps children rendered by an embedded Mermaid host — and any orphaned
 * Mermaid-managed surface elements — out of the root canvas.
 * Current owner children use the root surface's local exclusion set, so a
 * nested scoped renderer can project the same models without changing shared
 * model state. Rendering and hit-testing share this boundary; hidden root
 * children must never intercept input intended for the embedded host.
 */
export class MermaidEmbeddedChildVisibility extends LifeCycleWatcher {
  static override readonly key = "mermaid-embedded-child-visibility";

  private readonly _disposables = new DisposableGroup();
  private _surfaceDisposables: DisposableGroup | null = null;

  override mounted() {
    const gfx = this.std.get(GfxControllerIdentifier);
    this._disposables.add(
      this.std.store.slots.blockUpdated.subscribe(() => this._recompute()),
    );
    // The surface view can mount after this watcher. Readonly documents do not
    // produce a model write that would otherwise initialize the exclusion set.
    this._disposables.add(
      gfx.surfaceView$.subscribe(() => {
        this._bindSurfaceObservers();
        this._recompute();
      }),
    );
    this._bindSurfaceObservers();
    this._recompute();
  }

  override unmounted() {
    this._surfaceDisposables?.dispose();
    this._surfaceDisposables = null;
    this._disposables.dispose();
    const surface = this.std.getOptional(GfxControllerIdentifier)
      ?.surfaceComponent as LocallyFilteredSurface | null | undefined;
    surface?.setLocallyExcludedElementIds(new Set());
  }

  private _bindSurfaceObservers() {
    this._surfaceDisposables?.dispose();
    this._surfaceDisposables = null;
    const surfaceModel = this.std.getOptional(GfxControllerIdentifier)?.surface;
    if (!surfaceModel) return;
    const disposables = new DisposableGroup();
    disposables.add(
      surfaceModel.elementAdded.subscribe(() => this._recompute()),
    );
    disposables.add(
      surfaceModel.elementUpdated.subscribe(({ props }) => {
        if ("mermaidRole" in props) this._recompute();
      }),
    );
    disposables.add(
      surfaceModel.elementRemoved.subscribe(() => this._recompute()),
    );
    this._surfaceDisposables = disposables;
  }

  private _recompute() {
    const surface = this.std.getOptional(GfxControllerIdentifier)
      ?.surfaceComponent as LocallyFilteredSurface | null | undefined;
    surface?.setLocallyExcludedElementIds(
      collectEmbeddedMermaidRootExclusions(this.std.store),
    );
  }
}
