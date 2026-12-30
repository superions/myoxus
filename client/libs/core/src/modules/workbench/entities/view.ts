import { Entity, LiveData } from "@myoxus/infra";
import type { Location, To } from "react-router";
import { isEqual } from "lodash-es";
import {
  parseNavigationQuery,
  stringifyNavigationQuery,
} from "../../../utils/navigation-query";
import { Observable } from "rxjs";

import { createNavigableHistory } from "../../../utils/navigable-history";
import type {
  WorkbenchToolId,
  WorkbenchToolLayout,
  WorkbenchViewFamily,
} from "../../server/stores/user-preferences";
import type { ViewIconName } from "../constants";
import { ViewScope } from "../scopes/view";
import {
  ContextSurface,
  type ContextSurfaceDescriptor,
} from "./context-surface";
import {
  moveVisibleTool,
  type ResolvedWorkbenchToolLayout,
  resolveWorkbenchToolLayout,
} from "./tool-layout";

type ToolLayoutBinding = {
  token: symbol;
  workspaceId: string;
  viewFamily: WorkbenchViewFamily;
  override: WorkbenchToolLayout | null;
  persist: (layout: WorkbenchToolLayout) => void;
  openToolHost: () => void;
  closeToolHost: () => void;
  isToolHostOpen?: () => boolean;
};

export class View extends Entity<{
  id: string;
  defaultLocation?: To | undefined;
  title?: string;
  icon?: ViewIconName;
}> {
  scope = this.framework.createScope(ViewScope, {
    view: this as View,
  });

  get id() {
    return this.props.id;
  }

  set id(id: string) {
    this.props.id = id;
  }

  contextSurfaces$ = new LiveData<ContextSurface[]>([]);
  private contextSurfaceSequence = 0;

  scrollPositions = new WeakMap<
    Location,
    | number
    | {
        centerX: number;
        centerY: number;
        zoom: number;
      }
  >();

  private toolLayoutBinding$ = new LiveData<ToolLayoutBinding | null>(null);
  private transientVisibleToolIds$ = new LiveData<readonly WorkbenchToolId[]>(
    [],
  );
  private transientCollapsedToolIds$ = new LiveData<readonly WorkbenchToolId[]>(
    [],
  );
  /** Exclusive focused tool set (e.g. KI-Chat opened alone) that does not overwrite persisted layout. */
  private exclusiveToolIds$ = new LiveData<readonly WorkbenchToolId[]>([]);
  readonly exclusiveToolsActive$ = LiveData.computed(
    (get) => get(this.exclusiveToolIds$).length > 0,
  );
  readonly transientOpenedPanel$ = new LiveData(false);
  readonly toolViewFamily$ = LiveData.computed(
    (get) => get(this.toolLayoutBinding$)?.viewFamily ?? "document-page",
  );
  /** Pure persisted layout; never includes transient-only tools. */
  readonly persistedToolLayout$ = LiveData.computed((get) => {
    const binding = get(this.toolLayoutBinding$);
    const surfaces = get(this.contextSurfaces$);
    const viewFamily = binding?.viewFamily ?? "document-page";
    return resolveWorkbenchToolLayout({
      viewFamily,
      registeredToolIds: surfaces
        .filter(
          (surface) =>
            surface.viewFamilies.length === 0 ||
            surface.viewFamilies.includes(viewFamily),
        )
        .map((surface) => surface.id),
      override: binding?.override ?? null,
    });
  });
  /** Display layout merging exclusive and transient overlays onto persistedToolLayout$. */
  readonly toolLayout$ = LiveData.computed(
    (get): ResolvedWorkbenchToolLayout => {
      const persisted = get(this.persistedToolLayout$);
      const surfaces = get(this.contextSurfaces$);
      const exclusive = get(this.exclusiveToolIds$);
      const transientVisible = get(this.transientVisibleToolIds$);
      const transientCollapsed = get(this.transientCollapsedToolIds$);
      const orderedSet = new Set(persisted.orderedToolIds);
      const transientCollapsedSet = new Set(transientCollapsed);

      if (exclusive.length > 0) {
        const registeredExclusive = exclusive.filter((id) =>
          orderedSet.has(id),
        );
        if (registeredExclusive.length > 0) {
          const transientExtra = transientVisible.filter(
            (id) => orderedSet.has(id) && !registeredExclusive.includes(id),
          );
          const visibleToolIds = [...transientExtra, ...registeredExclusive];
          const orderedToolIds = [
            ...visibleToolIds,
            ...persisted.orderedToolIds.filter(
              (id) => !visibleToolIds.includes(id),
            ),
          ];
          const collapsedToolIds = visibleToolIds.filter((id) =>
            transientCollapsedSet.has(id),
          );
          return { orderedToolIds, visibleToolIds, collapsedToolIds };
        }
      }

      if (transientVisible.length === 0 && transientCollapsed.length === 0) {
        return persisted;
      }

      const persistedVisibleSet = new Set(persisted.visibleToolIds);
      const persistedCollapsedSet = new Set(persisted.collapsedToolIds);
      const transientVisibleSet = new Set(
        transientVisible.filter((id) => orderedSet.has(id)),
      );

      if (transientVisibleSet.size === 0) {
        return persisted;
      }

      // Place transiently opened tools (not pinned in persisted visibleToolIds)
      // at their descriptor order so Find & Replace (order 5) surfaces at the
      // top of the Context Panel without mutating persistedToolLayout$.
      const transientOnlyIds = [...transientVisibleSet].filter(
        (id) => !persistedVisibleSet.has(id),
      );
      let displayOrdered: readonly WorkbenchToolId[];
      if (transientOnlyIds.length > 0) {
        const orderById = new Map(surfaces.map((s) => [s.id, s.order]));
        const transientOnlySet = new Set(transientOnlyIds);
        const mutableOrdered = persisted.orderedToolIds.filter(
          (id) => !transientOnlySet.has(id),
        );
        const sortedTransient = [...transientOnlyIds].sort(
          (a, b) =>
            (orderById.get(a) ?? Number.MAX_SAFE_INTEGER) -
            (orderById.get(b) ?? Number.MAX_SAFE_INTEGER),
        );
        for (const id of sortedTransient) {
          const targetOrder = orderById.get(id) ?? Number.MAX_SAFE_INTEGER;
          const insertAt = mutableOrdered.findIndex(
            (existing) =>
              (orderById.get(existing) ?? Number.MAX_SAFE_INTEGER) >
              targetOrder,
          );
          if (insertAt === -1) {
            mutableOrdered.push(id);
          } else {
            mutableOrdered.splice(insertAt, 0, id);
          }
        }
        displayOrdered = mutableOrdered;
      } else {
        displayOrdered = persisted.orderedToolIds;
      }

      const visibleToolIds = displayOrdered.filter(
        (id) => persistedVisibleSet.has(id) || transientVisibleSet.has(id),
      );
      const collapsedToolIds = visibleToolIds.filter((id) => {
        if (transientVisibleSet.has(id)) {
          return transientCollapsedSet.has(id);
        }
        return persistedCollapsedSet.has(id);
      });

      return {
        orderedToolIds: displayOrdered,
        visibleToolIds,
        collapsedToolIds,
      };
    },
  );
  readonly toolHeaderFocusRequest$ = new LiveData<{
    id: WorkbenchToolId;
    sequence: number;
  } | null>(null);
  private toolHeaderFocusSequence = 0;

  // Initialize once before the LiveData seeds capture the pane's route/history.
  readonly history = createNavigableHistory({
    initialEntries: [this.props.defaultLocation ?? { pathname: "/all" }],
    initialIndex: 0,
  });
  private lastPathname = this.history.location.pathname;
  private readonly closeGuards = new Set<() => boolean | Promise<boolean>>();
  readonly hasCloseGuards$ = new LiveData(false);
  private unblockHistory: (() => void) | null = null;

  constructor() {
    super();
    this.disposables.push(
      this.history.listen((update) => {
        if (update.location.pathname !== this.lastPathname) {
          this.lastPathname = update.location.pathname;
          this.clearTransientTools();
        }
      }),
    );
  }

  /** A leased dialog may outlive its originating renderer. Register its public
   * close owner here before a pane/history intent can remove that origin. The
   * disposer belongs to the dialog/session, not the mounting editor view. */
  registerCloseGuard(guard: () => boolean | Promise<boolean>) {
    this.closeGuards.add(guard);
    this.hasCloseGuards$.next(true);
    this.bindGuardedHistory();
    return () => {
      this.closeGuards.delete(guard);
      this.hasCloseGuards$.next(this.closeGuards.size > 0);
      if (!this.closeGuards.size) {
        this.unblockHistory?.();
        this.unblockHistory = null;
      }
    };
  }
  /** Unguarded callers stay synchronous. Any failed participant vetoes the
   * intent; a guard registered during a pending decision was not admitted. */
  requestCloseGuards(): boolean | Promise<boolean> {
    const guards = [...this.closeGuards];
    const advance = (index: number): boolean | Promise<boolean> => {
      const guard = guards[index];
      if (!guard)
        return [...this.closeGuards].every((current) =>
          guards.includes(current),
        );
      if (!this.closeGuards.has(guard)) return advance(index + 1);
      try {
        const decision = guard();
        return typeof decision === "boolean"
          ? decision && advance(index + 1)
          : decision.then(
              (allowed) => allowed && advance(index + 1),
              () => false,
            );
      } catch {
        return false;
      }
    };
    return advance(0);
  }
  private bindGuardedHistory() {
    if (this.unblockHistory || !this.closeGuards.size) return;
    this.unblockHistory = this.history.block((intent) => {
      const origin = this.history.location;
      const proceed = (allowed: boolean) => {
        if (!allowed || this.history.location !== origin) return;
        // A blocker's retry re-enters history. Remove only our registration for
        // that replay; other blockers retain ownership of their own decisions.
        this.unblockHistory?.();
        this.unblockHistory = null;
        intent.retry();
        this.bindGuardedHistory();
      };
      const decision = this.requestCloseGuards();
      if (typeof decision === "boolean") proceed(decision);
      else void decision.then(proceed);
    });
  }

  location$ = LiveData.from<Location>(
    new Observable((subscriber) => {
      subscriber.next(this.history.location);
      return this.history.listen((update) => {
        subscriber.next(update.location);
      });
    }),
    this.history.location,
  );

  entries$ = LiveData.from<Location[]>(
    new Observable((subscriber) => {
      subscriber.next(this.history.entries);
      return this.history.listen(() => {
        subscriber.next(this.history.entries);
      });
    }),
    this.history.entries,
  );

  size$ = new LiveData(100);

  title$ = new LiveData(this.props.title ?? "");

  icon$ = new LiveData(this.props.icon ?? "allDocs");

  /** Split-pane routes own their inner scrolling; ordinary routes grow normally. */
  bodyViewportBounded$ = new LiveData(false);

  queryString$<T extends Record<string, unknown>>(
    parse: (search: string) => Partial<T> = (search) =>
      parseNavigationQuery(search, {
        parseNumbers: true,
        parseBooleans: true,
      }) as Partial<T>,
  ) {
    return this.location$.selector((v) => v.search).map(parse);
  }

  updateQueryString<T extends Record<string, unknown>>(
    patch: Partial<T>,
    {
      forceUpdate,
      parseNumbers,
      replace,
    }: {
      forceUpdate?: boolean;
      parseNumbers?: boolean;
      replace?: boolean;
    } = {},
  ) {
    const oldQueryStrings = parseNavigationQuery(location.search, {
      parseBooleans: true,
      parseNumbers: parseNumbers,
    });
    const newQueryStrings = { ...oldQueryStrings, ...patch };

    if (forceUpdate || !isEqual(oldQueryStrings, newQueryStrings)) {
      const search = stringifyNavigationQuery(newQueryStrings);

      const newState = {
        ...this.history.location,
        search,
      };

      if (replace) {
        this.history.replace(newState);
      } else {
        this.history.push(newState);
      }
    }
  }

  push(path: To) {
    this.history.push(path);
  }

  go(n: number) {
    this.history.go(n);
  }

  replace(path: To) {
    this.history.replace(path);
  }

  setSize(size?: number) {
    this.size$.next(size ?? 100);
  }

  addContextSurface(surface: ContextSurfaceDescriptor) {
    const descriptor = surface;
    const existing = this.contextSurfaces$.value.find(
      (candidate) => candidate.id === descriptor.id,
    );
    const sequence = existing?.sequence ?? this.contextSurfaceSequence++;
    const nextSurface = this.scope.createEntity(ContextSurface, {
      ...descriptor,
      sequence,
    });
    const nextSurfaces = [
      ...this.contextSurfaces$.value.filter(
        (candidate) => candidate.id !== descriptor.id,
      ),
      nextSurface,
    ].sort((a, b) => a.order - b.order || a.sequence - b.sequence);

    this.contextSurfaces$.next(nextSurfaces);
    return descriptor.id;
  }

  removeContextSurface(id: WorkbenchToolId) {
    this.contextSurfaces$.next(
      this.contextSurfaces$.value.filter((surface) => surface.id !== id),
    );
  }

  bindToolLayout(binding: Omit<ToolLayoutBinding, "token">): () => void {
    const token = Symbol("workbench-tool-layout-binding");
    this.toolLayoutBinding$.next({ ...binding, token });
    return () => {
      if (this.toolLayoutBinding$.value?.token === token) {
        this.toolLayoutBinding$.next(null);
      }
    };
  }

  private persistToolLayout(layout: ResolvedWorkbenchToolLayout) {
    const binding = this.toolLayoutBinding$.value;
    if (!binding) return;
    const override: WorkbenchToolLayout = {
      workspaceId: binding.workspaceId,
      viewFamily: binding.viewFamily,
      ...layout,
    };
    this.toolLayoutBinding$.next({ ...binding, override });
    binding.persist(override);
  }

  private isRegisteredForCurrentFamily(id: WorkbenchToolId) {
    const viewFamily = this.toolViewFamily$.value;
    return this.contextSurfaces$.value.some(
      (surface) =>
        surface.id === id &&
        (surface.viewFamilies.length === 0 ||
          surface.viewFamilies.includes(viewFamily)),
    );
  }

  isTransientTool(id: WorkbenchToolId) {
    return (
      this.transientVisibleToolIds$.value.includes(id) &&
      !this.persistedToolLayout$.value.visibleToolIds.includes(id)
    );
  }

  /** True whenever `id` has a transient open or transient-expand override (including a collapsed pinned tool). */
  hasTransientToolOverride(id: WorkbenchToolId) {
    return (
      this.transientVisibleToolIds$.value.includes(id) ||
      this.transientCollapsedToolIds$.value.includes(id)
    );
  }

  private removeTransientTool(id: WorkbenchToolId) {
    if (this.transientVisibleToolIds$.value.includes(id)) {
      this.transientVisibleToolIds$.next(
        this.transientVisibleToolIds$.value.filter(
          (candidate) => candidate !== id,
        ),
      );
    }
    if (this.transientCollapsedToolIds$.value.includes(id)) {
      this.transientCollapsedToolIds$.next(
        this.transientCollapsedToolIds$.value.filter(
          (candidate) => candidate !== id,
        ),
      );
    }
  }

  clearTransientTools(options?: { closeHost?: boolean }) {
    const closeHost = options?.closeHost ?? true;
    const shouldClose =
      closeHost &&
      this.transientOpenedPanel$.value &&
      this.transientVisibleToolIds$.value.length > 0;
    if (this.transientVisibleToolIds$.value.length > 0) {
      this.transientVisibleToolIds$.next([]);
    }
    if (!closeHost && this.exclusiveToolIds$.value.length > 0) {
      this.exclusiveToolIds$.next([]);
    }
    if (this.transientCollapsedToolIds$.value.length > 0) {
      if (this.exclusiveToolIds$.value.length === 0) {
        this.transientCollapsedToolIds$.next([]);
      } else {
        this.transientCollapsedToolIds$.next(
          this.transientCollapsedToolIds$.value.filter((id) =>
            this.exclusiveToolIds$.value.includes(id),
          ),
        );
      }
    }
    if (this.transientOpenedPanel$.value) {
      this.transientOpenedPanel$.next(false);
    }
    if (shouldClose) {
      this.toolLayoutBinding$.value?.closeToolHost();
    }
  }

  /**
   * Open one tool exclusively in the Context Panel (e.g. KI-Chat via the FAB)
   * without mutating the user's persisted multi-tool layout. Additional tools
   * selected afterwards via `showTool` attach alongside it until closed.
   */
  showExclusiveTool(id: WorkbenchToolId) {
    if (!this.isRegisteredForCurrentFamily(id)) {
      return;
    }
    this.removeTransientTool(id);
    if (this.transientVisibleToolIds$.value.length > 0) {
      this.transientVisibleToolIds$.next([]);
    }
    if (this.transientCollapsedToolIds$.value.length > 0) {
      this.transientCollapsedToolIds$.next([]);
    }
    if (this.transientOpenedPanel$.value) {
      this.transientOpenedPanel$.next(false);
    }
    this.exclusiveToolIds$.next([id]);
    this.toolLayoutBinding$.value?.openToolHost();
    this.toolHeaderFocusRequest$.next({
      id,
      sequence: this.toolHeaderFocusSequence++,
    });
  }

  /** Open a registered tool transiently without writing to user preferences. */
  showTransientTool(id: WorkbenchToolId) {
    if (!this.isRegisteredForCurrentFamily(id)) {
      return;
    }
    const binding = this.toolLayoutBinding$.value;
    const persisted = this.persistedToolLayout$.value;
    const alreadyVisibleAndExpanded =
      persisted.visibleToolIds.includes(id) &&
      !persisted.collapsedToolIds.includes(id);

    if (alreadyVisibleAndExpanded) {
      binding?.openToolHost();
      return;
    }

    if (!this.transientVisibleToolIds$.value.includes(id)) {
      this.transientVisibleToolIds$.next([
        ...this.transientVisibleToolIds$.value,
        id,
      ]);
    }
    if (this.transientCollapsedToolIds$.value.includes(id)) {
      this.transientCollapsedToolIds$.next(
        this.transientCollapsedToolIds$.value.filter(
          (candidate) => candidate !== id,
        ),
      );
    }
    if (!(binding?.isToolHostOpen?.() ?? false)) {
      this.transientOpenedPanel$.next(true);
    }
    binding?.openToolHost();
  }

  /** Dismiss a transient tool without touching persisted layout preferences. */
  dismissTransientTool(id: WorkbenchToolId) {
    if (
      !this.transientVisibleToolIds$.value.includes(id) &&
      !this.transientCollapsedToolIds$.value.includes(id)
    ) {
      return;
    }
    this.removeTransientTool(id);
    const shouldCloseHost =
      this.toolLayout$.value.visibleToolIds.length === 0 ||
      (this.transientOpenedPanel$.value &&
        this.transientVisibleToolIds$.value.length === 0);
    if (shouldCloseHost) {
      this.transientOpenedPanel$.next(false);
      this.toolLayoutBinding$.value?.closeToolHost();
    }
  }

  showTool(id: WorkbenchToolId) {
    if (!this.contextSurfaces$.value.some((surface) => surface.id === id)) {
      return;
    }
    if (this.exclusiveToolIds$.value.length > 0) {
      this.removeTransientTool(id);
      if (!this.exclusiveToolIds$.value.includes(id)) {
        this.exclusiveToolIds$.next([...this.exclusiveToolIds$.value, id]);
      }
      this.toolLayoutBinding$.value?.openToolHost();
      this.toolHeaderFocusRequest$.next({
        id,
        sequence: this.toolHeaderFocusSequence++,
      });
      return;
    }
    this.removeTransientTool(id);
    if (this.transientOpenedPanel$.value) {
      this.transientOpenedPanel$.next(false);
    }
    const current = this.persistedToolLayout$.value;
    if (
      !current.visibleToolIds.includes(id) ||
      current.collapsedToolIds.includes(id)
    ) {
      this.persistToolLayout({
        orderedToolIds: current.orderedToolIds.includes(id)
          ? current.orderedToolIds
          : [...current.orderedToolIds, id],
        visibleToolIds: current.visibleToolIds.includes(id)
          ? current.visibleToolIds
          : [...current.visibleToolIds, id],
        collapsedToolIds: current.collapsedToolIds.filter(
          (candidate) => candidate !== id,
        ),
      });
    }
    this.toolLayoutBinding$.value?.openToolHost();
    this.toolHeaderFocusRequest$.next({
      id,
      sequence: this.toolHeaderFocusSequence++,
    });
  }

  /** Open a registered product-default tool without materializing an override. */
  showDefaultTool(id: WorkbenchToolId) {
    const binding = this.toolLayoutBinding$.value;
    if (
      !binding ||
      binding.override !== null ||
      !this.contextSurfaces$.value.some((surface) => surface.id === id) ||
      !this.persistedToolLayout$.value.visibleToolIds.includes(id)
    ) {
      return;
    }
    binding.openToolHost();
    this.toolHeaderFocusRequest$.next({
      id,
      sequence: this.toolHeaderFocusSequence++,
    });
  }

  /** Resolve each existing surface's draft before a pane is removed. */
  requestClose(next: () => void) {
    const decision = this.requestCloseGuards();
    if (typeof decision === "boolean") {
      if (decision) this.requestSurfaceClose(next);
    } else
      void decision.then((allowed) => {
        if (allowed) this.requestSurfaceClose(next);
      });
  }
  private requestSurfaceClose(next: () => void) {
    const surfaces = [...this.contextSurfaces$.value];
    const bindingToken = this.toolLayoutBinding$.value?.token;
    const advance = (index: number) => {
      if (this.toolLayoutBinding$.value?.token !== bindingToken) return;
      const surface = surfaces[index];
      if (!surface) {
        // A newly mounted surface was not part of this close decision.
        if (
          this.contextSurfaces$.value.some(
            (current) => !surfaces.includes(current),
          )
        )
          return;
        next();
        return;
      }
      if (!this.contextSurfaces$.value.includes(surface)) {
        advance(index + 1);
        return;
      }
      let continued = false;
      surface.requestClose(() => {
        if (continued) return;
        continued = true;
        advance(index + 1);
      });
    };
    advance(0);
  }

  hideTool(id: WorkbenchToolId) {
    if (!this.toolLayout$.value.visibleToolIds.includes(id)) return;
    const binding = this.toolLayoutBinding$.value;
    const surface = this.contextSurfaces$.value.find(
      (surface) => surface.id === id,
    );
    let continued = false;
    const hide = () => {
      if (continued || this.toolLayoutBinding$.value?.token !== binding?.token)
        return;
      if (surface && !this.contextSurfaces$.value.includes(surface)) return;
      continued = true;
      // Resolve current layout after an asynchronous decision, never a stale copy.
      const display = this.toolLayout$.value;
      if (!display.visibleToolIds.includes(id)) return;
      // Retain unavailable IDs in preferences, but never focus an absent card.
      const focusableIds = display.orderedToolIds.filter(
        (candidate) =>
          display.visibleToolIds.includes(candidate) &&
          this.contextSurfaces$.value.some(
            (surface) =>
              surface.id === candidate &&
              (surface.viewFamilies.length === 0 ||
                surface.viewFamilies.includes(this.toolViewFamily$.value)),
          ),
      );
      const visibleIndex = focusableIds.indexOf(id);
      const nextFocusId =
        focusableIds[visibleIndex + 1] ?? focusableIds[visibleIndex - 1];
      const persisted = this.persistedToolLayout$.value;
      if (this.exclusiveToolIds$.value.includes(id)) {
        this.removeTransientTool(id);
        const remaining = this.exclusiveToolIds$.value.filter(
          (candidate) => candidate !== id,
        );
        this.exclusiveToolIds$.next(remaining);
        if (remaining.length === 0) {
          this.transientOpenedPanel$.next(false);
          this.toolLayoutBinding$.value?.closeToolHost();
        } else if (nextFocusId) {
          this.toolHeaderFocusRequest$.next({
            id: nextFocusId,
            sequence: this.toolHeaderFocusSequence++,
          });
        }
        return;
      }
      const isTransientOnly = !persisted.visibleToolIds.includes(id);

      this.removeTransientTool(id);

      if (isTransientOnly) {
        const shouldCloseHost =
          this.toolLayout$.value.visibleToolIds.length === 0 ||
          (this.transientOpenedPanel$.value &&
            this.transientVisibleToolIds$.value.length === 0);
        if (shouldCloseHost) {
          this.transientOpenedPanel$.next(false);
          this.toolLayoutBinding$.value?.closeToolHost();
        } else if (nextFocusId) {
          this.toolHeaderFocusRequest$.next({
            id: nextFocusId,
            sequence: this.toolHeaderFocusSequence++,
          });
        }
        return;
      }

      this.persistToolLayout({
        ...persisted,
        visibleToolIds: persisted.visibleToolIds.filter(
          (candidate) => candidate !== id,
        ),
        collapsedToolIds: persisted.collapsedToolIds.filter(
          (candidate) => candidate !== id,
        ),
      });
      if (nextFocusId) {
        this.toolHeaderFocusRequest$.next({
          id: nextFocusId,
          sequence: this.toolHeaderFocusSequence++,
        });
      } else {
        this.transientOpenedPanel$.next(false);
        this.toolLayoutBinding$.value?.closeToolHost();
      }
    };
    if (surface) surface.requestClose(hide);
    else hide();
  }

  toggleToolCollapsed(id: WorkbenchToolId) {
    const display = this.toolLayout$.value;
    if (!display.visibleToolIds.includes(id)) return;
    if (this.exclusiveToolIds$.value.includes(id)) {
      const collapsed = this.transientCollapsedToolIds$.value.includes(id);
      this.transientCollapsedToolIds$.next(
        collapsed
          ? this.transientCollapsedToolIds$.value.filter(
              (candidate) => candidate !== id,
            )
          : [...this.transientCollapsedToolIds$.value, id],
      );
      return;
    }
    const persisted = this.persistedToolLayout$.value;
    if (!persisted.visibleToolIds.includes(id)) {
      const collapsed = this.transientCollapsedToolIds$.value.includes(id);
      this.transientCollapsedToolIds$.next(
        collapsed
          ? this.transientCollapsedToolIds$.value.filter(
              (candidate) => candidate !== id,
            )
          : [...this.transientCollapsedToolIds$.value, id],
      );
      return;
    }

    const wasCollapsed = display.collapsedToolIds.includes(id);
    this.removeTransientTool(id);
    this.persistToolLayout({
      ...persisted,
      collapsedToolIds: wasCollapsed
        ? persisted.collapsedToolIds.filter((candidate) => candidate !== id)
        : persisted.collapsedToolIds.includes(id)
          ? persisted.collapsedToolIds
          : [...persisted.collapsedToolIds, id],
    });
  }

  moveTool(id: WorkbenchToolId, targetIndex: number) {
    const display = this.toolLayout$.value;
    if (!display.visibleToolIds.includes(id)) return;
    if (this.exclusiveToolIds$.value.includes(id)) {
      const current = [...this.exclusiveToolIds$.value];
      const fromIndex = current.indexOf(id);
      if (fromIndex < 0) return;
      const exclusiveSet = new Set(current);
      const displayWithoutMoved = display.visibleToolIds.filter(
        (candidate) => candidate !== id,
      );
      const clampedDisplayTarget = Math.max(
        0,
        Math.min(targetIndex, displayWithoutMoved.length),
      );
      // Count only exclusive tools ahead of the drop index so leading transient
      // tools (e.g. Find & Replace) do not skew the drop position.
      const exclusiveTarget = displayWithoutMoved
        .slice(0, clampedDisplayTarget)
        .filter((candidate) => exclusiveSet.has(candidate)).length;
      current.splice(fromIndex, 1);
      const destination = Math.max(
        0,
        Math.min(exclusiveTarget, current.length),
      );
      if (destination === fromIndex) return;
      current.splice(destination, 0, id);
      this.exclusiveToolIds$.next(current);
      return;
    }
    const persisted = this.persistedToolLayout$.value;
    const persistedVisibleSet = new Set(persisted.visibleToolIds);
    const displayWithoutMoved = display.visibleToolIds.filter(
      (candidate) => candidate !== id,
    );
    const clampedDisplayTarget = Math.max(
      0,
      Math.min(targetIndex, displayWithoutMoved.length),
    );
    // Count only persisted tools ahead of the drop index so transient siblings
    // never leak into the persisted override.
    const persistedTargetIndex = displayWithoutMoved
      .slice(0, clampedDisplayTarget)
      .filter((candidate) => persistedVisibleSet.has(candidate)).length;

    if (!persistedVisibleSet.has(id)) {
      const wasCollapsed = display.collapsedToolIds.includes(id);
      const promotedBase: ResolvedWorkbenchToolLayout = {
        orderedToolIds: persisted.orderedToolIds.includes(id)
          ? persisted.orderedToolIds
          : [...persisted.orderedToolIds, id],
        visibleToolIds: [...persisted.visibleToolIds, id],
        collapsedToolIds: wasCollapsed
          ? [...persisted.collapsedToolIds, id]
          : persisted.collapsedToolIds,
      };
      this.removeTransientTool(id);
      if (this.transientOpenedPanel$.value) {
        this.transientOpenedPanel$.next(false);
      }
      this.persistToolLayout(
        moveVisibleTool(promotedBase, id, persistedTargetIndex),
      );
      return;
    }

    const next = moveVisibleTool(persisted, id, persistedTargetIndex);
    if (next !== persisted) this.persistToolLayout(next);
  }

  getScrollPosition() {
    return this.scrollPositions.get(this.history.location);
  }

  setScrollPosition(
    position:
      | number
      | {
          centerX: number;
          centerY: number;
          zoom: number;
        },
  ) {
    this.scrollPositions.set(this.history.location, position);
  }

  setTitle(title: string) {
    this.title$.next(title);
  }

  setIcon(icon: ViewIconName) {
    this.icon$.next(icon);
  }
}
