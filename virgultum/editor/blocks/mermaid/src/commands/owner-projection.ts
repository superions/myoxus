import { getSurfaceBlock } from "@virgultum/canvas-runtime/surface";
import { Bound } from "@virgultum/core/primitives/gfx";
import type { MermaidBlockModel } from "@virgultum/core/models";
import type { Command } from "@virgultum/core/runtime";
import { getMermaidGfxFamilyHooks } from "../families/runtime/gfx-family-hooks-registry.js";
import { getMermaidGfxTitleBandHeight } from "../families/runtime/gfx-element-projection.js";
import { serializeMermaidVisualFamilyData } from "../families/runtime/gfx-family-data.js";
import { resolveMermaidSourceLifecycle } from "../families/runtime/source-lifecycle.js";
import {
  MermaidGfxThemeUnavailableError,
  resolveMermaidGfxTheme,
} from "../mermaid-gfx-theme.js";
import { prepareMermaidGfxVisualTransfer } from "../mermaid-gfx-graph-adapters.js";
import { getMermaidVisualModel } from "./model-resolution.js";
import { resolveMermaidEffectiveBlockTitle } from "../mermaid-title-projection.js";
import { getMermaidBlockSource, hashMermaidSource } from "../utils.js";
import {
  inspectMermaidVisualModelFromProjectionGroup,
  materializeMermaidVisualModelWithStd,
  mermaidProjectionOwnerAppearanceMatchesTheme,
  mermaidProjectionOwnerMatchesVisualModel,
  preserveMermaidProjectionOwnerGeometry,
  reconcileMermaidProjectionOwnerWithVisualModel,
  removeMermaidProjectionOwnerChildren,
  type MermaidMaterializationResult,
  updateMermaidBlockVisualProps,
} from "./materialization.js";
import { resolveMermaidGfxProjectionOwner } from "../presentation/gfx-projection-owner.js";
import { readMermaidLegacyReference } from "../presentation/legacy-linked-owner.js";
import { canProjectMermaidNatively } from "../presentation/owner.js";
export const ensureMermaidProjectionOwnerCommand: Command<
  {
    capture?: boolean;
    model: MermaidBlockModel;
    preferSource?: boolean;
  },
  {
    changed: boolean;
  }
> = (ctx, next) => {
  if (ctx.std.store.readonly) {
    next({ changed: false });
    return;
  }
  const source = getMermaidBlockSource(ctx.model.props);
  if (!source.trim() || !getSurfaceBlock(ctx.std.store)) return;
  try {
    resolveMermaidGfxTheme();
  } catch (error) {
    if (!(error instanceof MermaidGfxThemeUnavailableError)) throw error;
    next({
      changed: false,
    });
    return;
  }
  const sourceHash = hashMermaidSource(source);
  const sourceChanged = ctx.model.props.sourceHash !== sourceHash;
  const directOwner = resolveMermaidGfxProjectionOwner(ctx.model);
  const usesDirectOwner = Boolean(
    directOwner &&
    (directOwner.childElementIds.length > 0 ||
      !readMermaidLegacyReference(ctx.model)),
  );
  if (directOwner && usesDirectOwner) {
    const lifecycle = resolveMermaidSourceLifecycle(source);
    const parent = ctx.std.store.getParent(ctx.model);
    const nativeOwner = parent?.flavour === "myoxus:surface";
    const retainedLifecycle = ctx.model.props.lastValidSource
      ? resolveMermaidSourceLifecycle(ctx.model.props.lastValidSource)
      : null;
    const changesNativeFamily = Boolean(
      nativeOwner &&
      retainedLifecycle &&
      canProjectMermaidNatively(retainedLifecycle.resolution) &&
      (!canProjectMermaidNatively(lifecycle.resolution) ||
        lifecycle.resolution.diagramType !==
          retainedLifecycle.resolution.diagramType),
    );
    if (!lifecycle.canReconcileProjection || changesNativeFamily) {
      next({ changed: false });
      return;
    }
    if (!canProjectMermaidNatively(lifecycle.resolution)) {
      if (nativeOwner) {
        next({ changed: false });
        return;
      }
      const changed = directOwner.childElementIds.length > 0;
      if (changed) {
        if (ctx.capture !== false) ctx.std.store.captureSync();
        removeMermaidProjectionOwnerChildren(ctx, directOwner.model);
        ctx.model.props.lastValidSource = source;
        updateMermaidBlockVisualProps(ctx.model, source, null);
        if (ctx.capture !== false) ctx.std.store.captureSync();
      }
      next({ changed });
      return;
    }
    // A scheduled ensure follows semantic edits and reloads. Resolve persisted
    // bindings before matching children; a cold parse would replace retained
    // C4 objects and discard their manually positioned geometry.
    const resolvedVisualModel = getMermaidVisualModel(ctx.model);
    const visualModel = resolvedVisualModel
      ? prepareMermaidGfxVisualTransfer(source, resolvedVisualModel)
      : null;
    if (!visualModel) {
      next({ changed: false });
      return;
    }
    // Page and native owners share title semantics. Only title rendering is
    // native-only; otherwise a Page edit writes a title that every subsequent
    // ensure mistakes for a Source change and reflows user geometry.
    visualModel.diagramTitle = resolveMermaidEffectiveBlockTitle(
      ctx.model.props,
    );
    const run = (fn: () => void) => {
      // Derived reconciliation uses one untracked Y.Doc transaction, including
      // nested child updates from other Store wrappers of the same document.
      if (ctx.capture === false) ctx.std.store.transact(fn, false);
      else fn();
    };
    if (directOwner.childElementIds.length === 0) {
      let materialized: MermaidMaterializationResult | null = null;
      run(() => {
        if (ctx.capture !== false) ctx.std.store.captureSync();
        materialized = materializeMermaidVisualModelWithStd(
          ctx,
          source,
          visualModel,
          directOwner,
        );
        if (materialized) {
          ctx.model.props.lastValidSource = source;
          updateMermaidBlockVisualProps(
            ctx.model,
            source,
            materialized.visualModel,
          );
        }
        if (ctx.capture !== false) ctx.std.store.captureSync();
      });
      next({ changed: Boolean(materialized) });
      return;
    }
    const ownerRead = inspectMermaidVisualModelFromProjectionGroup(
      ctx.std.store,
      directOwner.model,
      visualModel,
    );
    if (ownerRead.kind === "incomplete") {
      next({ changed: false });
      return;
    }
    if (ownerRead.kind === "conflict") {
      // Every child is hydrated on the surface, yet duplicate semantic IDs or
      // broken endpoints prevent readback. Reconcile cleanly from authoritative
      // Source (using family-measured insert layout) and prune excess children
      // instead of leaving the diagram permanently stuck.
      const healedVisualModel =
        getMermaidGfxFamilyHooks(visualModel)?.prepareInsertProjection?.(
          source,
          visualModel,
          ctx.std.provider,
        ) ?? visualModel;
      healedVisualModel.diagramTitle = resolveMermaidEffectiveBlockTitle(
        ctx.model.props,
      );
      const previousBound = Bound.deserialize(directOwner.model.xywh);
      const anchorX = Number.isFinite(previousBound.x) ? previousBound.x : 0;
      const anchorY = Number.isFinite(previousBound.y) ? previousBound.y : 0;
      const titleBandHeight =
        nativeOwner && Boolean(healedVisualModel.diagramTitle?.trim())
          ? getMermaidGfxTitleBandHeight(healedVisualModel)
          : 0;
      run(() => {
        if (ctx.capture !== false) ctx.std.store.captureSync();
        reconcileMermaidProjectionOwnerWithVisualModel(
          ctx,
          directOwner.model,
          healedVisualModel,
          healedVisualModel,
          { x: anchorX, y: anchorY + titleBandHeight },
        );
        ctx.model.props.lastValidSource = source;
        updateMermaidBlockVisualProps(ctx.model, source, healedVisualModel);
        if (ctx.capture !== false) ctx.std.store.captureSync();
      });
      next({ changed: true });
      return;
    }
    const ownerAnchorModel = ownerRead.visualModel;
    const projectedVisualModel = preserveMermaidProjectionOwnerGeometry(
      ctx.std.store,
      directOwner.model,
      visualModel,
    );
    const ownerMatchesSource = mermaidProjectionOwnerMatchesVisualModel(
      ctx.std.store,
      directOwner.model,
      projectedVisualModel,
    );
    const themeChanged = !mermaidProjectionOwnerAppearanceMatchesTheme(
      ctx.std.store,
      directOwner.model,
      projectedVisualModel,
    );
    const shouldReconcile = Boolean(
      ctx.preferSource || sourceChanged || themeChanged || !ownerMatchesSource,
    );
    const nextFamilyData = serializeMermaidVisualFamilyData(
      projectedVisualModel.familyData,
    );
    const needsPropUpdate =
      ctx.model.props.lastValidSource !== source ||
      ctx.model.props.diagramType !== projectedVisualModel.diagramType ||
      ctx.model.props.sourceHash !== sourceHash ||
      ctx.model.props.familyData !== nextFamilyData;
    if (!shouldReconcile && !needsPropUpdate) {
      next({ changed: false });
      return;
    }
    run(() => {
      if (shouldReconcile) {
        if (ctx.capture !== false) ctx.std.store.captureSync();
        reconcileMermaidProjectionOwnerWithVisualModel(
          ctx,
          directOwner.model,
          projectedVisualModel,
          ownerAnchorModel,
        );
      }
      if (ctx.model.props.lastValidSource !== source) {
        ctx.model.props.lastValidSource = source;
      }
      updateMermaidBlockVisualProps(ctx.model, source, projectedVisualModel);
      if (shouldReconcile && ctx.capture !== false) {
        ctx.std.store.captureSync();
      }
    });
    next({ changed: shouldReconcile });
    return;
  }
  next({ changed: false });
};
