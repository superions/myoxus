// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  autoUpdate,
  type ReferenceElement,
  type SideObject,
} from "@floating-ui/dom";
import { batch, effect, signal, untracked } from "@preact/signals-core";
import { EdgelessLegacySlotIdentifier } from "@virgultum/canvas-runtime/surface";
import { TableSelection } from "@virgultum/content/data";
import {
  CodeBlockModel,
  ImageBlockModel,
  ListBlockModel,
  ParagraphBlockModel,
} from "@virgultum/core/models";
import { nextTick } from "@virgultum/core/primitives/utils";
import {
  type BlockComponent,
  BlockSelection,
  type NativeEditorWidget,
  TextSelection,
} from "@virgultum/core/runtime";
import {
  GfxBlockElementModel,
  type GfxController,
  type GfxModel,
  GfxPrimitiveElementModel,
} from "@virgultum/core/runtime/gfx";
import {
  EditorI18nProvider,
  type EditorSelectionControls,
  type EditorSelectionState,
  ToolbarContext,
  ToolbarFlag,
  ToolbarRegistryIdentifier,
  presentToolbarActions,
  resolveToolbarActions,
} from "@virgultum/core/services";
import { matchModels } from "@virgultum/core/utils";

import {
  createBlocksReference,
  createRangeReference,
  createSurfaceElementsReference,
  resolveMermaidOwnerToolbarReference,
  resolveSurfaceSideInsets,
} from "./anchor-geometry";
import {
  computeToolbarProjectionKey,
  positionOverlayAnchor,
  restoreToolbarOwnerFocus,
} from "./extension";

const VISIBLE_CHANNELS_MASK =
  ToolbarFlag.Text |
  ToolbarFlag.Native |
  ToolbarFlag.Block |
  ToolbarFlag.Hovering |
  ToolbarFlag.Surface;

const SELECTION_PRIORITY_MASK =
  ToolbarFlag.Text | ToolbarFlag.Native | ToolbarFlag.Block;

const IDLE_STATE: EditorSelectionState = {
  open: false,
  key: "",
  placement: "top",
  primary: [],
  more: [],
};

const DRAG_LEAVE_DEBOUNCE_MS = 144;

const DEFAULT_NOTE_BLOCK_MODELS = [
  ParagraphBlockModel,
  ListBlockModel,
  CodeBlockModel,
  ImageBlockModel,
];

function classifyCanvasModel(surfaceFlavour: string, model: GfxModel): string {
  if (model instanceof GfxBlockElementModel) {
    return `${surfaceFlavour}:${model.flavour.split(":").pop()}`;
  }
  if (model instanceof GfxPrimitiveElementModel) {
    return `${surfaceFlavour}:${model.type}`;
  }
  return surfaceFlavour;
}

function groupCanvasModels(
  surfaceFlavour: string,
  models: readonly GfxModel[],
): [string, GfxModel[]][] {
  const map = new Map<string, GfxModel[]>();
  for (const model of models) {
    const key = classifyCanvasModel(surfaceFlavour, model);
    const bucket = map.get(key);
    if (bucket) bucket.push(model);
    else map.set(key, [model]);
  }
  return Array.from(map.entries());
}

function createTrailingTimer<Args extends unknown[]>(
  handler: (...args: Args) => void,
  waitMs: number,
): { trigger: (...args: Args) => void; clear: () => void } {
  let handle: ReturnType<typeof setTimeout> | null = null;
  let lastRun = 0;
  let queuedArgs: Args | null = null;

  const flush = () => {
    handle = null;
    if (!queuedArgs) return;
    lastRun = Date.now();
    const args = queuedArgs;
    queuedArgs = null;
    handler(...args);
  };

  return {
    trigger(...args: Args) {
      const elapsed = Date.now() - lastRun;
      if (elapsed >= waitMs) {
        if (handle !== null) {
          clearTimeout(handle);
          handle = null;
        }
        queuedArgs = null;
        lastRun = Date.now();
        handler(...args);
        return;
      }
      queuedArgs = args;
      if (handle === null) {
        handle = setTimeout(flush, waitMs - elapsed);
      }
    },
    clear() {
      if (handle !== null) {
        clearTimeout(handle);
        handle = null;
      }
      queuedArgs = null;
    },
  };
}

/**
 * Signal-driven coordinator translating Virgultum selection, hover, and canvas
 * events into `EditorChromeHost` toolbar snapshots and anchor bounds.
 */
export class SelectionToolbarController {
  toolbar: HTMLElement | null = null;
  readonly sideOptions$ = signal<Partial<SideObject> | null>(null);
  readonly referenceElement$ = signal<(() => ReferenceElement | null) | null>(
    null,
  );
  private readonly anchorNode$ = signal<HTMLElement | null>(null);
  private readonly snapshot$ = signal<EditorSelectionState>(IDLE_STATE);
  readonly controls: EditorSelectionControls;

  constructor(readonly widget: NativeEditorWidget) {
    this.controls = {
      getSnapshot: () => this.snapshot$.peek(),
      subscribe: (listener) => this.snapshot$.subscribe(() => listener()),
      setAnchor: (node) => {
        this.anchorNode$.value = node;
      },
      setFloating: (floating) => {
        this.toolbar = floating;
        this.toolbarRegistry.floatingElement = floating;
        this.toolbarRegistry.message$
          .peek()
          ?.setFloating(floating ?? undefined);
      },
      dismiss: () => this.toolbarRegistry.flags.reset(),
      activate: () => restoreToolbarOwnerFocus(this),
    };
  }

  get std() {
    return this.widget.std;
  }

  get host() {
    return this.widget.host;
  }

  get disposables() {
    return this.widget.disposables;
  }

  get toolbarRegistry() {
    return this.std.get(ToolbarRegistryIdentifier);
  }

  getBoundingClientRect(): DOMRect {
    return this.widget.getBoundingClientRect();
  }

  readonly handleEvent: NativeEditorWidget["handleEvent"] = (...args) =>
    this.widget.handleEvent(...args);

  setReferenceElementWithRange(range: Range | null): void {
    this.referenceElement$.value = range
      ? () => createRangeReference(range)
      : null;
  }

  setReferenceElementWithHtmlElement(element: Element | null): void {
    this.referenceElement$.value = element ? () => element : null;
  }

  setReferenceElementWithBlocks(blocks: BlockComponent[]): void {
    this.referenceElement$.value =
      blocks.length > 0 ? () => createBlocksReference(blocks) : null;
  }

  setReferenceElementWithElements(
    gfx: GfxController,
    elements: GfxModel[],
  ): void {
    this.referenceElement$.value =
      elements.length > 0
        ? () =>
            createSurfaceElementsReference(gfx, elements, () =>
              this.getBoundingClientRect(),
            )
        : null;
  }

  updateWithSurface(
    ctx: ToolbarContext,
    shouldActivate: boolean,
    elementIds: string[],
  ): void {
    const { gfx } = ctx;
    const { surface } = gfx;
    const models =
      shouldActivate && surface
        ? elementIds
            .map((id) => gfx.getElementById(id))
            .filter((item): item is GfxModel => item !== null)
        : [];
    const active = Boolean(surface && models.length > 0);
    const locked = active && models.some((item) => item.isLocked());
    const grouped =
      active && surface ? groupCanvasModels(surface.flavour, models) : [];

    const flavour = locked
      ? "myoxus:surface:locked"
      : grouped.length === 1
        ? grouped[0][0]
        : "myoxus:surface";

    batch(() => {
      ctx.flags.toggle(ToolbarFlag.Surface, active);
      ctx.elementsMap$.value = new Map(grouped);
      if (!active) return;

      const anchorTargets =
        resolveMermaidOwnerToolbarReference(gfx, models) ?? models;
      this.setReferenceElementWithElements(gfx, anchorTargets);
      this.sideOptions$.value = resolveSurfaceSideInsets(grouped, locked);
      ctx.flavour$.value = flavour;
      ctx.placement$.value = locked ? "top" : "top-start";
      ctx.flags.refresh(ToolbarFlag.Surface);
    });
  }

  connect(): void {
    const ctx = new ToolbarContext(this.std);
    const state = { disposed: false, surfaceQueued: false };
    this.disposables.add(() => {
      state.disposed = true;
    });

    const enqueueSurfaceSync = () => {
      if (state.surfaceQueued) return;
      state.surfaceQueued = true;
      queueMicrotask(() => {
        state.surfaceQueued = false;
        if (state.disposed || !ctx.flags.isSurface()) return;
        const selected = ctx.gfx.selection.selectedIds;
        this.updateWithSurface(
          ctx,
          ctx.surfaceActivated && selected.length > 0,
          selected,
        );
      });
    };

    this.attachDocumentSelectionStreams(ctx, state, enqueueSurfaceSync);
    this.attachCanvasAndGestureStreams(ctx, enqueueSurfaceSync);
    this.attachReactiveEffects(ctx);

    this.disposables.add(() => {
      this.snapshot$.value = { ...this.snapshot$.peek(), open: false };
      this.toolbar = null;
      this.toolbarRegistry.floatingElement = null;
    });
  }

  private attachDocumentSelectionStreams(
    ctx: ToolbarContext,
    lifecycle: { disposed: boolean },
    enqueueSurfaceSync: () => void,
  ): void {
    const { std, disposables, toolbarRegistry } = this;
    const { flags, flavour$, placement$ } = toolbarRegistry;

    const openNoteRange = (channel: ToolbarFlag, range: Range | null) => {
      this.setReferenceElementWithRange(range);
      this.sideOptions$.value = null;
      flavour$.value = "myoxus:note";
      placement$.value = toolbarRegistry.getModulePlacement("myoxus:note");
      flags.refresh(channel);
    };

    const refreshSelectedBlocks = (blockId: string) => {
      const ids = std.selection
        .filter$(BlockSelection)
        .peek()
        .map((sel) => sel.blockId);
      if (!ids.includes(blockId)) return;
      batch(() => {
        this.setReferenceElementWithBlocks(
          ids
            .map((id) => std.view.getBlock(id))
            .filter((view): view is BlockComponent => view !== null),
        );
        flags.refresh(ToolbarFlag.Block);
      });
    };

    disposables.add(
      std.selection.find$(TextSelection).subscribe((sel) => {
        const range = std.range.value ?? null;
        const hasSpan =
          Boolean(sel) &&
          !sel!.isCollapsed() &&
          sel!.from.length + (sel!.to?.length ?? 0) > 0;
        const active = ctx.textSelectionActivated && Boolean(range) && hasSpan;

        batch(() => {
          flags.toggle(ToolbarFlag.Text, active);
          if (active) openNoteRange(ToolbarFlag.Text, range);
        });
      }),
    );

    disposables.addFromEvent(document, "selectionchange", () => {
      if (this.toolbar?.contains(document.activeElement)) return;
      const range = std.range.value ?? null;
      const isTableArea =
        std.selection.find(TableSelection)?.data?.type === "area";
      const active =
        ctx.activated && Boolean(range && !range.collapsed) && isTableArea;

      batch(() => {
        if (
          flags.check(ToolbarFlag.Text) &&
          !std.host.contains(range?.commonAncestorContainer ?? null)
        ) {
          flags.toggle(ToolbarFlag.Text, false);
        }
        flags.toggle(ToolbarFlag.Native, active);
        if (active) openNoteRange(ToolbarFlag.Native, range);
      });
    });

    disposables.add(
      std.selection.filter$(BlockSelection).subscribe((selections) => {
        const ids = selections.map((sel) => sel.blockId);
        let active = ctx.textSelectionActivated && ids.length > 0;
        let flavour = "myoxus:note";

        if (active && ids.length === 1) {
          const block = std.store.getBlock(ids[0]);
          if (block) {
            const candidate = block.model.flavour;
            if (
              toolbarRegistry.modules.has(candidate) ||
              toolbarRegistry.modules.has(`custom:${candidate}`)
            ) {
              flavour = candidate;
            } else {
              active = matchModels(block.model, DEFAULT_NOTE_BLOCK_MODELS);
            }
          }
        }

        batch(() => {
          flags.toggle(ToolbarFlag.Block, active);
          if (!active) return;

          this.setReferenceElementWithBlocks(
            ids
              .map((id) => std.view.getBlock(id))
              .filter((view): view is BlockComponent => view !== null),
          );
          this.sideOptions$.value = null;
          flavour$.value = flavour;
          placement$.value = toolbarRegistry.getModulePlacement(
            flavour,
            flavour === "myoxus:note" ? "top" : "top-start",
          );
          flags.refresh(ToolbarFlag.Block);
        });
      }),
    );

    disposables.add(
      std.selection.slots.changed.subscribe((entries) => {
        if (!ctx.activated) return;
        const bits = flags.value$.peek();
        if (
          flags.contains(ToolbarFlag.Hovering | ToolbarFlag.Hiding, bits) ||
          !flags.check(ToolbarFlag.Text, bits) ||
          !entries.some((entry) => entry.is(TextSelection))
        ) {
          return;
        }
        this.setReferenceElementWithRange(std.range.value ?? null);
        nextTick()
          .then(() => {
            if (!lifecycle.disposed) flags.refresh(ToolbarFlag.Text);
          })
          .catch(console.error);
      }),
    );

    disposables.add(
      std.view.viewUpdated.subscribe((rec) => {
        if (rec.type !== "block" || rec.method !== "add") return;
        if (flags.isBlock()) refreshSelectedBlocks(rec.id);
        else if (flags.isSurface()) flags.refresh(ToolbarFlag.Surface);
      }),
    );

    disposables.add(
      std.store.slots.blockUpdated.subscribe((rec) => {
        if (rec.type !== "update") return;
        if (flags.isBlock()) refreshSelectedBlocks(rec.id);
        else if (flags.isSurface()) enqueueSurfaceSync();
      }),
    );
  }

  private attachCanvasAndGestureStreams(
    ctx: ToolbarContext,
    enqueueSurfaceSync: () => void,
  ): void {
    const { std, host, disposables } = this;
    const { flags } = this.toolbarRegistry;

    disposables.add(
      ctx.gfx.selection.slots.updated.subscribe((selections) => {
        if (ctx.isPageMode) {
          if (
            std.host.contains(std.range.value?.commonAncestorContainer ?? null)
          ) {
            std.range.clear();
          }
          ctx.reset();
          return;
        }

        const ids = selections.flatMap((sel) =>
          sel.editing || sel.inoperable ? [] : sel.elements,
        );
        this.updateWithSurface(
          ctx,
          ctx.surfaceActivated && ids.length > 0,
          ids,
        );
      }),
    );

    disposables.add(
      ctx.gfx.surface$.subscribe((surface) => {
        if (!surface) return;
        disposables.add(
          surface.elementUpdated.subscribe(() => {
            if (flags.isSurface()) enqueueSurfaceSync();
          }),
        );
      }),
    );

    const suppress = () => flags.toggle(ToolbarFlag.Hiding, true);
    const release = () => flags.toggle(ToolbarFlag.Hiding, false);

    this.handleEvent("dragStart", () => {
      suppress();
      document.addEventListener("pointerup", release, { once: true });
    });
    this.handleEvent("nativeDrop", release);

    disposables.addFromEvent(host, "dragenter", suppress, { passive: false });
    const leaveTimer = createTrailingTimer((ev: DragEvent) => {
      if (ev.target === this.widget) return;
      const box = host.getBoundingClientRect();
      const inside =
        ev.x >= box.left &&
        ev.x <= box.right &&
        ev.y >= box.top &&
        ev.y <= box.bottom;
      if (!inside) release();
    }, DRAG_LEAVE_DEBOUNCE_MS);
    disposables.add(() => leaveTimer.clear());
    disposables.addFromEvent(host, "dragleave", leaveTimer.trigger, {
      passive: false,
    });

    const edgelessSlots = std.getOptional(EdgelessLegacySlotIdentifier);
    if (edgelessSlots) {
      disposables.add(edgelessSlots.elementResizeStart.subscribe(suppress));
      disposables.add(edgelessSlots.elementResizeEnd.subscribe(release));
    }
  }

  private attachReactiveEffects(ctx: ToolbarContext): void {
    const { disposables, toolbarRegistry } = this;
    const { flags, flavour$, message$, placement$ } = toolbarRegistry;

    disposables.add(
      effect(() => {
        const hover = message$.value;
        const bits = flags.value$.value;
        if (!ctx.activated || flags.contains(SELECTION_PRIORITY_MASK, bits)) {
          flags.toggle(ToolbarFlag.Hovering, false);
          return;
        }

        untracked(() =>
          batch(() => {
            flags.toggle(ToolbarFlag.Hovering, Boolean(hover));
            if (!hover) return;

            hover.setFloating(this.toolbar ?? undefined);
            this.setReferenceElementWithHtmlElement(hover.element);
            this.sideOptions$.value = null;
            flavour$.value = hover.flavour;
            placement$.value = toolbarRegistry.getModulePlacement(
              hover.flavour,
            );
            flags.refresh(ToolbarFlag.Hovering);
          }),
        );
      }),
    );

    disposables.add(
      effect(() => {
        const bits = flags.value$.value;
        void flags.revision$.value;
        void ctx.std.getOptional(EditorI18nProvider)?.locale$.value;

        const open =
          !flags.check(ToolbarFlag.Hiding, bits) &&
          flags.contains(VISIBLE_CHANNELS_MASK, bits);
        if (!open) {
          this.snapshot$.value = { ...this.snapshot$.peek(), open: false };
          return;
        }

        const flavour = flavour$.value;
        const resolved = resolveToolbarActions(ctx, flavour);
        const primary = presentToolbarActions(resolved.primaryActionGroup, ctx);
        if (primary.length === 0) {
          ctx.reset();
          return;
        }

        this.snapshot$.value = {
          open: true,
          key: computeToolbarProjectionKey(ctx, flavour),
          placement:
            placement$.value === "inner" ? "bottom-end" : placement$.value,
          primary,
          more: presentToolbarActions(resolved.moreActionGroup, ctx),
        };
      }),
    );

    disposables.add(
      effect(() => {
        const anchor = this.anchorNode$.value;
        const buildRef = this.referenceElement$.value;
        const bits = flags.value$.value;
        const placement = placement$.value;
        const side = this.sideOptions$.value;

        if (
          !anchor ||
          !buildRef ||
          flags.check(ToolbarFlag.Hiding, bits) ||
          bits === ToolbarFlag.None
        ) {
          return;
        }

        const reference = buildRef();
        if (!reference) return;

        return autoUpdate(
          reference,
          anchor,
          () => {
            const rect = reference.getBoundingClientRect();
            const detachedEmptyRange =
              !(reference instanceof Element) &&
              rect.width === 0 &&
              rect.height === 0 &&
              reference.getClientRects?.().length === 0;
            if (detachedEmptyRange) return;

            positionOverlayAnchor(
              anchor,
              this.widget.getBoundingClientRect(),
              rect,
              side?.top ?? 0,
              placement === "inner",
            );
          },
          { animationFrame: true, elementResize: false },
        );
      }),
    );
  }
}
