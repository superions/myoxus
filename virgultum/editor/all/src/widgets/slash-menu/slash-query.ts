// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  EditorI18nProvider,
  resolveEditorMessage,
  resolveLegacyEditorText,
  type EditorI18nMessage as Msg,
  type EditorI18nService as I18n,
} from "@virgultum/core/services";
import type {
  SlashMenuContext as Ctx,
  SlashMenuItem as Item,
  SlashMenuSubMenu,
} from "@virgultum/core/slash-menu";

const KEBAB_RE = /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/;
const NON_WORD_RE = /[^\p{L}\p{N}]+/u;
const LEGACY_GROUP_RE = /^([^_]*)_([^@]*)(?:@(.*))?$/;

export interface ParsedSlashMenuGroup {
  groupIndex: number;
  groupId: string;
  groupLabel: Msg | string;
  itemIndex: number;
}

export const isSubMenuItem = (i: Item): i is SlashMenuSubMenu => "subMenu" in i;
export const getSlashMenuItemId = (i: Item) => i.id ?? i.name ?? "legacy-item";
export const getSlashMenuI18n = (c: Ctx) =>
  c.std.getOptional(EditorI18nProvider) ?? undefined;
export const resolveSlashMenuText = (v: Msg | string | undefined, i?: I18n) =>
  v === undefined
    ? undefined
    : typeof v === "string"
      ? resolveLegacyEditorText(v, i)
      : resolveEditorMessage(v, i);
export const getSlashMenuItemLabel = (i: Item, i18n?: I18n) =>
  resolveSlashMenuText(i.label ?? i.name, i18n) ?? "";
export const getSlashMenuGroupLabel = (i: Item, i18n?: I18n) =>
  i.group
    ? (resolveSlashMenuText(parseGroup(i.group).groupLabel, i18n) ?? "")
    : "";

export function assertStableSlashMenuItemIdentities(
  items: readonly Item[],
  seen = new Set<string>(),
): void {
  for (const i of items) {
    if (i.label && !i.id)
      throw new Error("Localized slash-menu items require a stable id");
    if (i.id) {
      if (!KEBAB_RE.test(i.id))
        throw new Error(`Invalid slash-menu id: ${i.id}`);
      if (seen.has(i.id)) throw new Error(`Duplicate slash-menu id: ${i.id}`);
      seen.add(i.id);
    }
    if (isSubMenuItem(i)) assertStableSlashMenuItemIdentities(i.subMenu, seen);
  }
}
export function getSlashMenuItemSearchTerms(i: Item, i18n?: I18n): string[] {
  const loc = i18n?.locale$.value;
  const seen = new Set<string>();
  const aliases = (i.searchAlias ?? []).map((a) =>
    resolveSlashMenuText(a, i18n),
  );
  return [
    getSlashMenuItemLabel(i, i18n),
    i.label?.fallback ?? i.name,
    ...aliases,
  ].filter((t): t is string => {
    const k = t?.toLocaleLowerCase(loc);
    return Boolean(t && k && !seen.has(k) && seen.add(k));
  });
}
const score = (h: string, n: string) => {
  if (h === n) return 4;
  if (h.startsWith(n)) return 3.25;
  if (h.split(NON_WORD_RE).some((w) => w.startsWith(n))) return 3;
  return h.includes(n) ? 2 : 0;
};
/** Ranks exact > prefix > word-prefix > substring with +0.5 primary-label bonus. */
export function getSlashMenuSearchScore(i: Item, q: string, i18n?: I18n) {
  const norm = (s: string) => s.toLocaleLowerCase(i18n?.locale$.value);
  const needle = norm(q);
  if (!needle) return 0;
  const p = score(norm(getSlashMenuItemLabel(i, i18n)), needle);
  const terms = getSlashMenuItemSearchTerms(i, i18n);
  return terms.reduce(
    (b, t) => Math.max(b, score(norm(t), needle)),
    p ? p + 0.5 : 0,
  );
}
/** Parses structured group metadata or legacy `"4_Content & Media@2"` descriptors. */
export function parseGroup(
  g: NonNullable<Item["group"]>,
): ParsedSlashMenuGroup {
  if (typeof g !== "string")
    return {
      groupIndex: g.order,
      groupId: g.id,
      groupLabel: g.label,
      itemIndex: g.itemOrder,
    };
  const m = LEGACY_GROUP_RE.exec(g);
  const groupId = m ? m[2] : "";
  return {
    groupIndex: Number.parseInt(m ? m[1] : g, 10),
    groupId,
    groupLabel: groupId,
    itemIndex: Number.parseInt(m?.[3] ?? "", 10),
  };
}

const cmp = (a: number, b: number) =>
  Number.isNaN(a) ? -1 : Number.isNaN(b) ? 1 : a - b;
const sortOrder = (a: Item, b: Item): number => {
  if (!a.group || !b.group) return a.group ? 1 : b.group ? -1 : 0;
  const [l, r] = [parseGroup(a.group), parseGroup(b.group)];
  return l.groupIndex !== r.groupIndex
    ? cmp(l.groupIndex, r.groupIndex)
    : l.groupId !== r.groupId
      ? l.groupId.localeCompare(r.groupId)
      : cmp(l.itemIndex, r.itemIndex);
};

export function buildSlashMenuItems(
  items: Item[],
  ctx: Ctx,
  transform?: (i: Item) => Item,
): Item[] {
  const list = transform ? items.map(transform) : items;
  assertStableSlashMenuItemIdentities(list);
  return list
    .filter((i) => !i.when || i.when(ctx))
    .sort(sortOrder)
    .map((i) =>
      isSubMenuItem(i)
        ? { ...i, subMenu: buildSlashMenuItems(i.subMenu, ctx) }
        : { ...i },
    );
}
