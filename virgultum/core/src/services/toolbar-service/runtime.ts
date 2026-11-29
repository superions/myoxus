// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { signal } from "@preact/signals-core";

import { type Container, createIdentifier } from "../../primitives/di/index";
import { nextTick } from "../../primitives/utils/index";
import {
  type BlockComponent,
  BlockSelection,
  type BlockStdScope,
  StdIdentifier,
  SurfaceSelection,
  isBlockComponent,
} from "../../runtime/index";
import {
  GfxControllerIdentifier,
  type GfxElementModelView,
  type GfxModel,
} from "../../runtime/gfx/index";
import {
  type BaseSelection,
  type BlockModel,
  Extension,
  type ExtensionType,
  type SelectionConstructor,
} from "../../store/index";
import { DocModeProvider } from "../doc-mode-service";
import { EditPropsStore } from "../edit-props-store";
import { FeatureFlagService } from "../feature-flag-service";
import { TelemetryProvider, type TelemetryService } from "../telemetry-service";
import { ThemeProvider } from "../theme-service";
import type {
  ToolbarModule,
  ToolbarModuleConfig,
  ToolbarPlacement,
} from "./action-resolver";
import { Flags } from "./state-flags";

export interface ToolbarHoverMessage {
  flavour: string;
  element: Element;
  setFloating: (element?: Element) => void;
}

const COMBINED_SURFACE_SCOPES = new Set<string>([
  "myoxus:surface",
  "myoxus:surface:locked",
  "myoxus:surface:alignment",
]);

type AnyConstructor = abstract new (...args: any) => any;

const MODULE_DI_TOKEN = "MyoxusToolbarModuleIdentifier";
const REGISTRY_DI_TOKEN = "MyoxusToolbarRegistryIdentifier";

export const ToolbarModuleIdentifier =
  createIdentifier<ToolbarModule>(MODULE_DI_TOKEN);

export const ToolbarRegistryIdentifier =
  createIdentifier<ToolbarRegistryExtension>(REGISTRY_DI_TOKEN);

/** Registers a declarative toolbar action module for a block or surface flavour. */
export function ToolbarModuleExtension(spec: ToolbarModule): ExtensionType {
  return {
    setup(container) {
      container.addImpl(ToolbarModuleIdentifier(spec.id.variant), spec);
    },
  };
}

/** Manages registered toolbar modules and live reactive channels for one editor scope. */
export class ToolbarRegistryExtension extends Extension {
  floatingElement: HTMLElement | null = null;
  readonly flags = new Flags();
  readonly flavour$ = signal<string>("myoxus:note");
  readonly placement$ = signal<ToolbarPlacement>("top");
  readonly message$ = signal<ToolbarHoverMessage | null>(null);
  readonly elementsMap$ = signal<Map<string, GfxModel[]>>(new Map());

  constructor(readonly std: BlockStdScope) {
    super();
  }

  private registeredModules(): Map<string, ToolbarModule> {
    return this.std.provider.getAll(ToolbarModuleIdentifier);
  }

  get readonlyTextSelectionActive(): boolean {
    if (!this.std.store.readonly) return false;
    for (const entry of this.registeredModules().values()) {
      if (entry.config.readonlyTextSelection?.(this.std)) {
        return true;
      }
    }
    return false;
  }

  get modules(): Map<string, ToolbarModule> {
    const allModules = this.registeredModules();
    if (!this.readonlyTextSelectionActive) {
      return allModules;
    }

    const filtered = new Map<string, ToolbarModule>();
    for (const [flavourKey, entry] of allModules) {
      const readonlyActions = entry.config.readonlyTextSelection?.(this.std);
      if (!readonlyActions) continue;
      filtered.set(flavourKey, {
        ...entry,
        config: { ...entry.config, actions: readonlyActions },
      });
    }
    return filtered;
  }

  getModuleBy(flavour: string): ToolbarModuleConfig | null {
    return this.modules.get(flavour)?.config ?? null;
  }

  getModulePlacement(
    flavour: string,
    defaultPlacement: ToolbarPlacement = "top",
  ): ToolbarPlacement {
    const customConfig = this.getModuleBy(`custom:${flavour}`);
    if (customConfig?.placement) return customConfig.placement;
    return this.getModuleBy(flavour)?.placement ?? defaultPlacement;
  }

  static override setup(container: Container): void {
    container.addImpl(ToolbarRegistryIdentifier, this, [StdIdentifier]);
  }
}

function resolveHoverBlock(
  registry: ToolbarRegistryExtension,
): BlockComponent | null {
  const target = registry.message$.peek()?.element;
  return isBlockComponent(target) ? target : null;
}

/** Execution context supplied to toolbar predicates, dynamic generators, and commands. */
export class ToolbarContext {
  constructor(readonly std: BlockStdScope) {}

  get host() {
    return this.std.host;
  }
  get store() {
    return this.std.store;
  }
  get doc() {
    return this.std.store.doc;
  }
  get workspace() {
    return this.std.workspace;
  }
  get view() {
    return this.std.view;
  }
  get selection() {
    return this.std.selection;
  }
  get clipboard() {
    return this.std.clipboard;
  }
  get command() {
    return this.std.command;
  }
  get chain() {
    return this.std.command.chain();
  }
  get history() {
    return this.std.store.history.undoManager;
  }
  get readonly(): boolean {
    return this.std.store.readonly;
  }

  get docModeProvider() {
    return this.std.get(DocModeProvider);
  }
  get gfx() {
    return this.std.get(GfxControllerIdentifier);
  }
  get theme() {
    return this.std.get(ThemeProvider);
  }
  get settings() {
    return this.std.get(EditPropsStore);
  }
  get features() {
    return this.std.get(FeatureFlagService);
  }
  get toolbarRegistry(): ToolbarRegistryExtension {
    return this.std.get(ToolbarRegistryIdentifier);
  }
  get telemetryProvider() {
    return this.std.getOptional(TelemetryProvider);
  }

  get editorMode() {
    return this.docModeProvider.getEditorMode() ?? "page";
  }
  get isPageMode(): boolean {
    return this.editorMode === "page";
  }
  get isEdgelessMode(): boolean {
    return this.editorMode === "edgeless";
  }

  get flags(): Flags {
    return this.std.get(ToolbarRegistryIdentifier).flags;
  }
  get flavour$() {
    return this.std.get(ToolbarRegistryIdentifier).flavour$;
  }
  get placement$() {
    return this.std.get(ToolbarRegistryIdentifier).placement$;
  }
  get message$() {
    return this.std.get(ToolbarRegistryIdentifier).message$;
  }
  get elementsMap$() {
    return this.std.get(ToolbarRegistryIdentifier).elementsMap$;
  }

  get activated(): boolean {
    if (this.readonly) return false;
    if (this.flags.accept() || this.host.event.active) return true;
    const focused = document.activeElement;
    if (
      this.toolbarRegistry.floatingElement?.contains(focused) ||
      this.host.contains(focused)
    ) {
      return true;
    }
    return this.isEdgelessMode;
  }

  get textSelectionActivated(): boolean {
    return this.activated || this.toolbarRegistry.readonlyTextSelectionActive;
  }

  get surfaceActivated(): boolean {
    if (this.activated) return true;
    if (!this.readonly || !this.isEdgelessMode) return false;
    for (const mod of this.toolbarRegistry.modules.values()) {
      if (mod.config.readonlySelection?.(this.std) === true) {
        return true;
      }
    }
    return false;
  }

  get hasSelectedSurfaceModels(): boolean {
    return (
      this.flavour$.peek().includes("surface") &&
      this.elementsMap$.peek().size > 0
    );
  }

  getSurfaceModels(): GfxModel[] {
    if (!this.hasSelectedSurfaceModels) return [];
    const activeFlavour = this.flavour$.peek();
    const bucketMap = this.elementsMap$.peek();
    if (COMBINED_SURFACE_SCOPES.has(activeFlavour)) {
      return Array.from(bucketMap.values()).flat();
    }
    return bucketMap.get(activeFlavour) ?? [];
  }

  matchModel<T extends AnyConstructor>(
    candidate: GfxModel | BlockModel | null,
    ctor: T,
  ): candidate is InstanceType<T> {
    return candidate instanceof ctor;
  }

  matchBlock<T extends AnyConstructor>(
    candidate: GfxElementModelView | BlockComponent | null,
    ctor: T,
  ): candidate is InstanceType<T> {
    return candidate instanceof ctor;
  }

  getSurfaceModelsByType<T extends AnyConstructor>(ctor: T): InstanceType<T>[] {
    return this.getSurfaceModels().filter((item): item is InstanceType<T> =>
      this.matchModel(item, ctor),
    );
  }

  getSurfaceBlocksByType<T extends AnyConstructor>(ctor: T): InstanceType<T>[] {
    if (!this.hasSelectedSurfaceModels) return [];
    const bucket = this.elementsMap$.peek().get(this.flavour$.peek());
    if (!bucket?.length) return [];
    const views: InstanceType<T>[] = [];
    for (const model of bucket) {
      const view = this.gfx.view.get(model.id) ?? null;
      if (this.matchBlock(view, ctor)) views.push(view);
    }
    return views;
  }

  getCurrentModelBy<T extends SelectionConstructor>(
    selectionType: T,
  ): GfxModel | BlockModel | null {
    const found = this.selection.find(selectionType);
    if (found) {
      if (found.is(SurfaceSelection)) {
        const primaryId = found.elements[0];
        return primaryId ? this.gfx.getElementById(primaryId) : null;
      }
      return this.store.getBlock(found.blockId)?.model ?? null;
    }
    return resolveHoverBlock(this.toolbarRegistry)?.model ?? null;
  }

  getCurrentModel(): GfxModel | BlockModel | null {
    return this.getCurrentModelBy(
      this.hasSelectedSurfaceModels ? SurfaceSelection : BlockSelection,
    );
  }

  getCurrentModelByType<T extends AnyConstructor>(
    ctor: T,
  ): InstanceType<T> | null {
    const model = this.getCurrentModel();
    return this.matchModel(model, ctor) ? model : null;
  }

  getCurrentBlockBy<T extends SelectionConstructor>(
    selectionType: T,
  ): GfxElementModelView | BlockComponent | null {
    const found = this.selection.find(selectionType);
    if (found) {
      if (found.is(SurfaceSelection)) {
        const primaryId = found.elements[0];
        const model = primaryId ? this.gfx.getElementById(primaryId) : null;
        return model ? (this.gfx.view.get(model.id) ?? null) : null;
      }
      const record = this.store.getBlock(found.blockId);
      return record ? this.view.getBlock(record.id) : null;
    }
    return resolveHoverBlock(this.toolbarRegistry);
  }

  getCurrentBlock(): GfxElementModelView | BlockComponent | null {
    return this.getCurrentBlockBy(
      this.hasSelectedSurfaceModels ? SurfaceSelection : BlockSelection,
    );
  }

  getCurrentBlockByType<T extends AnyConstructor>(
    ctor: T,
  ): InstanceType<T> | null {
    const block = this.getCurrentBlock();
    return this.matchBlock(block, ctor) ? block : null;
  }

  select(group: string, items: BaseSelection[] = []): void {
    nextTick()
      .then(() => this.selection.setGroup(group, items))
      .catch(console.error);
  }

  show(): void {
    this.flags.show();
  }

  hide(): void {
    this.flags.hide();
  }

  reset(): void {
    this.flags.reset();
    this.message$.value = null;
  }

  readonly track = (
    ...[eventName, details]: Parameters<TelemetryService["track"]>
  ): void => {
    const area = this.hasSelectedSurfaceModels ? "whiteboard" : "doc";
    this.telemetryProvider?.track(eventName, {
      segment: area,
      page: `${area} editor`,
      module: "toolbar",
      ...details,
    });
  };
}
