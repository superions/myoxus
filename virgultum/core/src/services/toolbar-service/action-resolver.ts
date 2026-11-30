// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Placement } from "@floating-ui/dom";
import type { MyoxusIconExportName } from "@myoxus/icons/names";

import type {
  BlockFlavourIdentifier,
  BlockStdScope,
} from "../../runtime/index";
import type { EditorI18nMessage } from "../i18n-service";
import type { ToolbarContext } from "./runtime";

export enum ActionPlacement {
  Start = 0,
  Normal = 1,
  End = 2,
  More = 4,
}

export type ToolbarText = string | EditorI18nMessage;
export type ToolbarPlacement =
  Extract<Placement, "top" | "top-start"> | "inner";

export type ToolbarContextGuard = boolean | ((ctx: ToolbarContext) => boolean);

export interface ToolbarEntryIdentity {
  id: string;
  placement?: ActionPlacement;
  score?: number;
  when?: ToolbarContextGuard;
  active?: ToolbarContextGuard;
}

export interface ToolbarPresentationProps {
  label?: ToolbarText;
  tooltip?: ToolbarText;
  icon?: MyoxusIconExportName;
  showLabel?: boolean;
}

export interface ToolbarChoiceOption {
  value: string;
  label: ToolbarText;
  icon?: MyoxusIconExportName;
  disabled?: boolean;
}

export type ToolbarControl =
  | {
      type: "choice";
      value: string | null;
      options: readonly ToolbarChoiceOption[];
      change: (next: string) => void;
      presentation?: "icons";
      onOpen?: () => void;
    }
  | {
      type: "color";
      value: string;
      change: (next: string) => void;
      swatches?: readonly string[];
      custom?: boolean;
      start?: () => () => void;
    }
  | {
      type: "menu";
      items: ToolbarActions;
      onOpen?: () => void;
      onClose?: () => void;
    }
  | { type: "native"; node: unknown }
  | {
      type: "notice";
      tone: "warning";
      title: ToolbarText;
      message: ToolbarText;
    }
  | {
      type: "number";
      value: number | string;
      change: (next: number | string) => void;
      min?: number;
      max?: number;
      step?: number;
      suffix?: string;
      presets?: readonly number[];
      onOpen?: () => void;
    }
  | {
      type: "text";
      value: string;
      change: (next: string) => void;
      placeholder?: ToolbarText;
      submit?: () => ToolbarText | null | void;
    }
  | { type: "toggle"; checked: boolean; change: (next: boolean) => void };

export type ToolbarControlSpec =
  ToolbarControl | ((ctx: ToolbarContext) => ToolbarControl | null);

export interface ToolbarAction
  extends ToolbarEntryIdentity, ToolbarPresentationProps {
  swatch?: string;
  shortcut?: string;
  variant?: "destructive";
  disabled?: ToolbarContextGuard;
  control?: ToolbarControlSpec;
  run?: (ctx: ToolbarContext, anchor?: HTMLElement, event?: MouseEvent) => void;
}

export interface ToolbarActionGenerator extends ToolbarEntryIdentity {
  generate: (ctx: ToolbarContext) => Omit<ToolbarAction, "id"> | null;
}

export interface ToolbarActionGroup<
  Entry extends ToolbarEntryIdentity = ToolbarAction | ToolbarActionGenerator,
>
  extends ToolbarEntryIdentity, ToolbarPresentationProps {
  actions: Entry[];
  control?: ToolbarControlSpec;
}

export interface ToolbarActionGroupGenerator extends ToolbarEntryIdentity {
  generate: (ctx: ToolbarContext) => Omit<ToolbarActionGroup, "id"> | null;
}

export type ToolbarGenericAction =
  | ToolbarAction
  | ToolbarActionGenerator
  | ToolbarActionGroup
  | ToolbarActionGroupGenerator;

export type ToolbarActions<
  Entry extends ToolbarEntryIdentity = ToolbarGenericAction,
> = Entry[];

export interface ToolbarModuleConfig {
  actions: ToolbarActions;
  when?: ToolbarContextGuard;
  placement?: ToolbarPlacement;
  replaceBase?: boolean;
  readonlySelection?: (std: BlockStdScope) => boolean;
  readonlyTextSelection?: (std: BlockStdScope) => ToolbarActions | null;
}

export interface ToolbarModule {
  readonly id: ReturnType<typeof BlockFlavourIdentifier>;
  readonly config: ToolbarModuleConfig;
}

export const defaultToolbarScore = Number.MAX_SAFE_INTEGER;

function evalGuard(
  guard: ToolbarContextGuard | undefined,
  ctx: ToolbarContext,
  fallback: boolean,
): boolean {
  return typeof guard === "function" ? guard(ctx) : (guard ?? fallback);
}

function isIdentifiedEntryArray(
  values: unknown[],
): values is ToolbarGenericAction[] {
  return (
    values.length > 0 &&
    values.every(
      (item) =>
        typeof item === "object" &&
        item !== null &&
        "id" in item &&
        typeof (item as { id?: unknown }).id === "string" &&
        (item as { id: string }).id.length > 0,
    )
  );
}

function mergeEntryObjects(
  base: Record<string, unknown>,
  override: Record<string, unknown>,
): Record<string, unknown> {
  const output: Record<string, unknown> = { ...base };
  for (const [prop, incoming] of Object.entries(override)) {
    const existing = output[prop];
    if (Array.isArray(existing) && Array.isArray(incoming)) {
      // Only deduplicate nested action arrays with explicit string IDs; preserve
      // primitive or unkeyed arrays verbatim instead of collapsing on key `undefined`.
      output[prop] =
        isIdentifiedEntryArray(existing) && isIdentifiedEntryArray(incoming)
          ? deduplicateEntries([...existing, ...incoming])
          : [...incoming];
    } else if (incoming !== undefined) {
      // Replace non-array object slots cleanly so stale keys from base entries do not leak.
      output[prop] = incoming;
    }
  }
  return output;
}

function deduplicateEntries(
  entries: ToolbarGenericAction[],
): ToolbarGenericAction[] {
  const index = new Map<string, ToolbarGenericAction>();
  for (const entry of entries) {
    const current = index.get(entry.id);
    index.set(
      entry.id,
      current
        ? (mergeEntryObjects(
            current as unknown as Record<string, unknown>,
            entry as unknown as Record<string, unknown>,
          ) as unknown as ToolbarGenericAction)
        : { ...entry },
    );
  }
  return Array.from(index.values());
}

/** Merges duplicate IDs, expands generators, and filters actions by their `when` guard. */
export function combine(
  actions: ToolbarActions,
  ctx: ToolbarContext,
): ToolbarGenericAction[] {
  const collapsed = deduplicateEntries(actions);
  const result: ToolbarGenericAction[] = [];

  for (const entry of collapsed) {
    let resolved: ToolbarGenericAction = {
      ...entry,
      placement: entry.placement ?? ActionPlacement.Normal,
    };

    if ("generate" in entry && typeof entry.generate === "function") {
      const produced = entry.generate(ctx);
      if (produced) {
        resolved = { ...resolved, ...produced } as ToolbarGenericAction;
      }
    }

    if (evalGuard(resolved.when, ctx, true)) {
      result.push(resolved);
    }
  }
  return result;
}

function orderResolvedEntries(
  left: ToolbarGenericAction,
  right: ToolbarGenericAction,
): number {
  const placementDiff =
    (left.placement ?? ActionPlacement.Normal) -
    (right.placement ?? ActionPlacement.Normal);
  if (placementDiff !== 0) return placementDiff;

  const scoreDiff =
    (left.score ?? defaultToolbarScore) - (right.score ?? defaultToolbarScore);
  if (scoreDiff !== 0) return scoreDiff;

  return left.id < right.id ? -1 : left.id > right.id ? 1 : 0;
}

function moduleMatchesContext(
  mod: ToolbarModule | undefined,
  ctx: ToolbarContext,
): mod is ToolbarModule {
  return Boolean(mod && evalGuard(mod.config.when, ctx, true));
}

function lookupKeysForFlavour(
  flavour: string,
  replaceBase: boolean,
): readonly string[] {
  const surfaceWildcards = flavour.includes("surface")
    ? ["myoxus:surface:*", "custom:myoxus:surface:*"]
    : [];
  const customFlavour = `custom:${flavour}`;

  return replaceBase
    ? [...surfaceWildcards, customFlavour, "myoxus:*", "custom:myoxus:*"]
    : [
        flavour,
        customFlavour,
        ...surfaceWildcards,
        "myoxus:*",
        "custom:myoxus:*",
      ];
}

/** Projects leaf toolbar entries into a single choice control descriptor. */
export function resolveToolbarChoice(
  entries: ToolbarActions,
  ctx: ToolbarContext,
  selected: string | null | undefined,
  onMenuOpen?: () => void,
): Extract<ToolbarControl, { type: "choice" }> {
  const candidates = combine(entries, ctx) as ToolbarAction[];

  return {
    type: "choice",
    value: selected ?? null,
    onOpen: onMenuOpen,
    options: candidates.map((item) => ({
      value: item.id,
      label: item.label ?? item.tooltip ?? item.id,
      icon: typeof item.icon === "string" ? item.icon : undefined,
      disabled: evalGuard(item.disabled, ctx, false),
    })),
    change(chosenId) {
      const target = candidates.find((item) => item.id === chosenId);
      if (!target || evalGuard(target.disabled, ctx, false)) return;
      target.run?.(ctx);
    },
  };
}

/** Resolves ordered primary and overflow toolbar groups for a target flavour. */
export function resolveToolbarActions(
  ctx: ToolbarContext,
  flavour: string,
): {
  primaryActionGroup: ToolbarGenericAction[];
  moreActionGroup: ToolbarGenericAction[];
} {
  const registered = ctx.toolbarRegistry.modules;
  const customMod = registered.get(`custom:${flavour}`);
  const replaceBase =
    moduleMatchesContext(customMod, ctx) &&
    Boolean(customMod.config.replaceBase);

  const rawActions: ToolbarGenericAction[] = [];
  for (const key of lookupKeysForFlavour(flavour, replaceBase)) {
    const mod = registered.get(key);
    if (moduleMatchesContext(mod, ctx)) {
      rawActions.push(...mod.config.actions);
    }
  }

  const sorted = combine(rawActions, ctx).sort(orderResolvedEntries);
  const primaryActionGroup: ToolbarGenericAction[] = [];
  const moreActionGroup: ToolbarGenericAction[] = [];

  for (const item of sorted) {
    if (item.placement === ActionPlacement.More) {
      moreActionGroup.push(item);
    } else {
      primaryActionGroup.push(item);
    }
  }

  return { primaryActionGroup, moreActionGroup };
}
