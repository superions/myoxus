// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { describe, expect, it, vi } from "vitest";

import { Container } from "../../../primitives/di/index";
import {
  BlockFlavourIdentifier,
  type BlockStdScope,
  StdIdentifier,
} from "../../../runtime/index";
import {
  ActionPlacement,
  Flags,
  ToolbarContext,
  ToolbarFlag,
  ToolbarModuleExtension,
  ToolbarRegistryExtension,
  ToolbarRegistryIdentifier,
  resolveToolbarActions,
  resolveToolbarChoice,
} from "../../../services/toolbar-service/index";

function createTestHarness(options?: {
  readonly?: boolean;
  extensions?: ReturnType<typeof ToolbarModuleExtension>[];
}) {
  const container = new Container();
  let provider!: ReturnType<Container["provider"]>;
  const std = {
    store: { readonly: options?.readonly ?? false },
    get provider() {
      return provider;
    },
    get(identifier: unknown) {
      return provider.get(identifier as never);
    },
    getOptional(identifier: unknown) {
      return provider.getOptional(identifier as never);
    },
  } as unknown as BlockStdScope;

  container.addImpl(StdIdentifier, () => std);
  ToolbarRegistryExtension.setup(container);
  for (const ext of options?.extensions ?? []) {
    ext.setup?.(container);
  }
  provider = container.provider();

  const registry = std.get(ToolbarRegistryIdentifier);
  const context = new ToolbarContext(std);
  return { std, registry, context };
}

describe("toolbar-service Flags", () => {
  it("tracks bitmasks, hide/show transitions, and revision bumps", () => {
    const flags = new Flags();
    expect(flags.value).toBe(ToolbarFlag.None);
    expect(flags.revision$.peek()).toBe(0);

    flags.refresh(ToolbarFlag.Text);
    expect(flags.isText()).toBe(true);
    expect(flags.revision$.peek()).toBe(1);

    flags.refresh(ToolbarFlag.Text);
    expect(flags.revision$.peek()).toBe(2);

    flags.hide();
    expect(flags.check(ToolbarFlag.Hiding)).toBe(true);
    expect(flags.accept()).toBe(true);

    flags.show();
    expect(flags.check(ToolbarFlag.Hiding)).toBe(false);
    expect(flags.accept()).toBe(false);

    flags.reset();
    expect(flags.value).toBe(ToolbarFlag.None);
  });
});

describe("toolbar-service registry & action resolution", () => {
  it("merges duplicate action groups, sorts deterministically, and partitions More actions", () => {
    const { context } = createTestHarness({
      extensions: [
        ToolbarModuleExtension({
          id: BlockFlavourIdentifier("myoxus:note"),
          config: {
            placement: "top",
            actions: [
              { id: "b.second", score: 20, label: "Second" },
              {
                id: "a.group",
                score: 10,
                actions: [{ id: "base-child", label: "Base child" }],
              },
              {
                id: "z.overflow",
                placement: ActionPlacement.More,
                label: "Overflow",
              },
            ],
          },
        }),
        ToolbarModuleExtension({
          id: BlockFlavourIdentifier("custom:myoxus:note"),
          config: {
            placement: "top-start",
            actions: [
              {
                id: "a.group",
                actions: [{ id: "custom-child", label: "Custom child" }],
              },
              {
                id: "a.start",
                placement: ActionPlacement.Start,
                label: "Start",
              },
              { id: "c.hidden", when: () => false, label: "Hidden" },
            ],
          },
        }),
      ],
    });

    expect(context.toolbarRegistry.getModulePlacement("myoxus:note")).toBe(
      "top-start",
    );

    const { primaryActionGroup, moreActionGroup } = resolveToolbarActions(
      context,
      "myoxus:note",
    );

    expect(primaryActionGroup.map((entry) => entry.id)).toEqual([
      "a.start",
      "a.group",
      "b.second",
    ]);
    const mergedGroup = primaryActionGroup[1];
    expect(
      "actions" in mergedGroup ? mergedGroup.actions.map((a) => a.id) : [],
    ).toEqual(["base-child", "custom-child"]);
    expect(moreActionGroup.map((entry) => entry.id)).toEqual(["z.overflow"]);
  });

  it("honors replaceBase while preserving surface wildcard modules", () => {
    const { context } = createTestHarness({
      extensions: [
        ToolbarModuleExtension({
          id: BlockFlavourIdentifier("myoxus:surface:shape"),
          config: {
            actions: [{ id: "base.shape", label: "Base shape" }],
          },
        }),
        ToolbarModuleExtension({
          id: BlockFlavourIdentifier("custom:myoxus:surface:shape"),
          config: {
            replaceBase: true,
            actions: [{ id: "custom.shape", label: "Custom shape" }],
          },
        }),
        ToolbarModuleExtension({
          id: BlockFlavourIdentifier("myoxus:surface:*"),
          config: {
            actions: [
              {
                id: "wildcard.lock",
                placement: ActionPlacement.End,
                label: "Lock",
              },
            ],
          },
        }),
      ],
    });

    const { primaryActionGroup } = resolveToolbarActions(
      context,
      "myoxus:surface:shape",
    );
    expect(primaryActionGroup.map((entry) => entry.id)).toEqual([
      "custom.shape",
      "wildcard.lock",
    ]);
  });

  it("isolates opt-in readonlyTextSelection actions while store is readonly", () => {
    const { context, registry } = createTestHarness({
      readonly: true,
      extensions: [
        ToolbarModuleExtension({
          id: BlockFlavourIdentifier("myoxus:note"),
          config: {
            actions: [{ id: "edit.bold", label: "Bold" }],
          },
        }),
        ToolbarModuleExtension({
          id: BlockFlavourIdentifier("custom:myoxus:note"),
          config: {
            actions: [{ id: "edit.ai", label: "Ask AI" }],
            readonlyTextSelection: () => [
              { id: "copy.quote", label: "Copy selection" },
            ],
          },
        }),
      ],
    });

    expect(registry.readonlyTextSelectionActive).toBe(true);
    const { primaryActionGroup } = resolveToolbarActions(
      context,
      "myoxus:note",
    );
    expect(primaryActionGroup.map((entry) => entry.id)).toEqual(["copy.quote"]);
  });

  it("projects leaf actions into a choice control and skips disabled items", () => {
    const { context } = createTestHarness();
    const enabledSpy = vi.fn();
    const disabledSpy = vi.fn();

    const control = resolveToolbarChoice(
      [
        { id: "opt-a", label: "Option A", run: enabledSpy },
        { id: "opt-b", label: "Option B", disabled: true, run: disabledSpy },
      ],
      context,
      "opt-a",
    );

    expect(control.type).toBe("choice");
    if (control.type !== "choice") return;
    expect(control.options).toEqual([
      { value: "opt-a", label: "Option A", icon: undefined, disabled: false },
      { value: "opt-b", label: "Option B", icon: undefined, disabled: true },
    ]);

    control.change("opt-b");
    expect(disabledSpy).not.toHaveBeenCalled();

    control.change("opt-a");
    expect(enabledSpy).toHaveBeenCalledTimes(1);
  });
});
