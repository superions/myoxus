// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  insertContent,
  openTemplateFieldPicker,
} from "@virgultum/content/rich-text";
import type {
  ListBlockModel,
  ParagraphBlockModel,
} from "@virgultum/core/models";
import {
  editorMessage as msg,
  MyoxusHostServiceIdentifier,
} from "@virgultum/core/services";
import type {
  SlashMenuActionItem,
  SlashMenuConfig,
  SlashMenuContext,
  SlashMenuItem,
} from "@virgultum/core/slash-menu";
import { type DeltaInsert, Slice, Text } from "@virgultum/core/store";
import { editorToast } from "@virgultum/core/utils";

export const MYOXUS_SLASH_MENU_WIDGET = "myoxus-slash-menu-widget";
export const SLASH_TRIGGER_KEYS = ["/", "、"] as const;

type Icon = SlashMenuActionItem["icon"];
type Ctx = SlashMenuContext;

export interface SlashCommandDescriptor {
  readonly id: string;
  readonly group: "date" | "actions";
  readonly itemOrder: number;
  readonly label: readonly [string, string];
  readonly icon: Icon;
  readonly desc?: readonly [string, string] | ((now: Date) => string);
  readonly alias?: readonly [string, string];
  readonly when?: (ctx: Ctx) => boolean;
  readonly run: (ctx: Ctx, now: Date) => void;
}

const M = "com.myoxus.";
const S = `${M}editor.slash.`;
const p2 = (n: number) => String(n).padStart(2, "0");
const ymd = (d: Date) =>
  `${d.getFullYear()}-${p2(d.getMonth() + 1)}-${p2(d.getDate())}`;
const ymdhm = (d: Date) =>
  `${ymd(d)} ${p2(d.getHours())}:${p2(d.getMinutes())}`;
const host = (c: Ctx) => c.std.getOptional(MyoxusHostServiceIdentifier);
const GROUPS = {
  date: { id: "date", label: msg("Date", "Date"), order: 6 },
  actions: { id: "actions", label: msg(`${M}actions`, "Actions"), order: 8 },
} as const;
const shift = ({ std, model }: Ctx, dir: -1 | 1) => {
  const { store } = std.host;
  const ref = dir < 0 ? store.getPrev(model) : store.getNext(model);
  const parent = ref ? store.getParent(ref) : null;
  if (ref && parent) store.moveBlocks([model], parent, ref, dir < 0);
};
const dup = ({ std, model }: Ctx) => {
  if (!(model.text instanceof Text)) return;
  const parent = std.host.store.getParent(model);
  if (!parent) return;
  const p = model as ParagraphBlockModel;
  const text = new Text(p.props.text.toDelta() as DeltaInsert[]);
  const checked = (model as ListBlockModel).props.checked;
  std.host.store.addBlock(
    model.flavour,
    { type: p.props.type, text, checked },
    parent,
    parent.children.indexOf(model),
  );
};
const copy = ({ std, model }: Ctx) => {
  const t = msg("Copied to clipboard", "Copied to clipboard");
  void std.clipboard
    .copy(Slice.fromModels(std.store, [model]))
    .then(() => editorToast(std.host, t))
    .catch(console.error);
};
const DATES: readonly [string, string, string, Icon, number?][] = [
  ["today", `${M}common.calendar.today`, "Today", "TodayIcon"],
  ["tomorrow", `${M}tomorrow`, "Tomorrow", "TomorrowIcon", 1],
  ["yesterday", `${M}yesterday`, "Yesterday", "YesterdayIcon", -1],
  ["now", `${M}time.now`, "Now", "NowIcon"],
];
const ACTS: readonly [string, number, Icon, string][] = [
  ["move-up", 0, "ArrowUpBigIcon", "Move Up"],
  ["move-down", 1, "ArrowDownBigIcon", "Move Down"],
  ["copy", 2, "CopyIcon", "Copy"],
  ["duplicate", 3, "DualLinkIcon", "Duplicate"],
  ["insert-document-field", 4, "TextTypeIcon", "Document fields"],
  ["delete", 4, "DeleteIcon", "Delete"],
  ["insert-building-block", 5, "TemplateIcon", "Insert building block…"],
];
const ACT_META: Record<string, [string, string?, ((c: Ctx) => boolean)?]> = {
  "move-up": [`${S}move-up`, "Shift this line up."],
  "move-down": [`${S}move-down`, "Shift this line down."],
  copy: ["Copy", "Copy this line to clipboard."],
  duplicate: [
    `${M}header.option.duplicate`,
    "Create a duplicate of this line.",
  ],
  delete: ["Delete", "Remove this line permanently."],
  "insert-document-field": [
    `${M}editor.field.document-fields`,
    undefined,
    (c) =>
      !c.std.store.readonly &&
      ["myoxus:paragraph", "myoxus:list"].includes(c.model.flavour) &&
      Boolean(host(c)?.openTemplateVariablePicker),
  ],
  "insert-building-block": [
    `${M}templates.blocks.insert`,
    undefined,
    (c) => !c.std.store.readonly && Boolean(host(c)?.openBuildingBlockPicker),
  ],
};
const RUN: Record<string, (c: Ctx) => void> = {
  "move-up": (c) => shift(c, -1),
  "move-down": (c) => shift(c, 1),
  copy,
  duplicate: dup,
  delete: ({ std, model }) => std.host.store.deleteBlock(model),
  "insert-document-field": ({ std, model }) =>
    openTemplateFieldPicker(std, model),
  "insert-building-block": (c) => host(c)?.openBuildingBlockPicker?.(c.std),
};
/** Declarative core slash-command catalog for `date` (order 6) and `actions` (order 8). */
export const CORE_SLASH_DESCRIPTORS: readonly SlashCommandDescriptor[] = [
  ...DATES.map(
    ([slug, k, fb, icon, delta], itemOrder): SlashCommandDescriptor => {
      const fmt =
        delta !== undefined
          ? (d: Date) =>
              ymd(new Date(d.getFullYear(), d.getMonth(), d.getDate() + delta))
          : slug === "now"
            ? ymdhm
            : ymd;
      const run = ({ std, model }: Ctx, now: Date) =>
        insertContent(std, model, fmt(delta === undefined ? now : new Date()));
      return {
        id: `action-${slug}`,
        group: "date",
        itemOrder,
        label: [k, fb],
        icon,
        desc: fmt,
        run,
      };
    },
  ),
  ...ACTS.map(([slug, itemOrder, icon, fb]): SlashCommandDescriptor => {
    const [k, descFb, when] = ACT_META[slug];
    return {
      id: `action-${slug}`,
      group: "actions",
      itemOrder,
      label: [k, fb],
      icon,
      when,
      run: RUN[slug],
      ...(descFb ? { desc: [`${S}${slug}-description`, descFb] as const } : {}),
      ...(slug === "delete"
        ? { alias: [`${S}remove-alias`, "remove"] as const }
        : {}),
    };
  }),
];

export const defaultSlashMenuConfig: SlashMenuConfig = {
  items: () => {
    const now = new Date();
    return CORE_SLASH_DESCRIPTORS.map((d): SlashMenuItem => {
      const label = msg(d.label[0], d.label[1]);
      const description = !d.desc
        ? undefined
        : typeof d.desc === "function"
          ? d.desc(now)
          : msg(d.desc[0], d.desc[1]);
      return {
        id: d.id,
        label,
        icon: d.icon,
        group: { ...GROUPS[d.group], itemOrder: d.itemOrder },
        ...(description ? { tooltip: { caption: label }, description } : {}),
        ...(d.alias ? { searchAlias: [msg(d.alias[0], d.alias[1])] } : {}),
        ...(d.when ? { when: d.when } : {}),
        action: (ctx) => d.run(ctx, now),
      };
    });
  },
};

export const mergeSlashMenuConfigs = (
  map: ReadonlyMap<string, SlashMenuConfig>,
): SlashMenuConfig => ({
  items: (ctx) =>
    [...map.values()].flatMap((c) =>
      typeof c.items === "function" ? c.items(ctx) : c.items,
    ),
  disableWhen: (ctx) =>
    [...map.values()].some((c) => Boolean(c.disableWhen?.(ctx))),
});
