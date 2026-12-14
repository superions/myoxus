// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  type ViewExtensionContext,
  ViewExtensionProvider,
} from "@virgultum/core/extensions";
import {
  BlockViewExtension,
  ConfigExtensionFactory,
  FlavourExtension,
  NativeContainerBlock,
} from "@virgultum/core/runtime";
import {
  EditorI18nProvider,
  resolveEditorMessage,
} from "@virgultum/core/services/data";
import {
  SlashMenuConfigExtension,
  type SlashMenuItem,
} from "@virgultum/core/slash-menu";
import { z } from "zod";
import { type CalcTableBlockModel, unavailable } from "./store";

export type CalcTableMount = (
  anchor: HTMLElement,
  model: CalcTableBlockModel,
) => () => void;
const optionsSchema = z.object({
  slashMenuItems: z.custom<SlashMenuItem[]>().optional(),
  mount: z.custom<CalcTableMount>((v) => typeof v === "function").optional(),
});
export type CalcTableOptions = z.infer<typeof optionsSchema>;
type Options = CalcTableOptions;
const config = ConfigExtensionFactory<Options>("myoxus:calc-table:reference");

/** The Page owns this leaf. Its host owns the editor instance and releases
 * it on detach, including when Virgultum moves the block. */
class CalcTableBlockComponent extends NativeContainerBlock<CalcTableBlockModel> {
  protected readonly blockStyles = "";
  protected mountBody() {
    const anchor = this.ownerDocument.createElement("div");
    anchor.contentEditable = "false";
    anchor.dataset.rangeSyncExclude = "true";
    this.append(anchor);
    const mount = this.std.getOptional(config.identifier)?.mount;
    if (mount) this.disposables.add(mount(anchor, this.model));
    else
      anchor.textContent = resolveEditorMessage(
        unavailable,
        this.std.getOptional(EditorI18nProvider) ?? undefined,
      );
    return null;
  }
}
export class CalcTableViewExtension extends ViewExtensionProvider<Options> {
  override name = "myoxus-calc-table";
  override schema = optionsSchema;
  override effect() {
    super.effect();
    if (!customElements.get("myoxus-calc-table"))
      customElements.define("myoxus-calc-table", CalcTableBlockComponent);
  }
  override setup(context: ViewExtensionContext, options?: Options) {
    if (context.scope !== "page" && context.scope !== "preview-page") return;
    super.setup(context, options);
    context.register([
      FlavourExtension("myoxus:calc-table"),
      BlockViewExtension("myoxus:calc-table", "myoxus-calc-table"),
    ]);
    if (context.scope === "page" && options)
      context.register([
        config(options),
        SlashMenuConfigExtension("myoxus:calc-table", {
          disableWhen: ({ model }) =>
            model.store.readonly || model.flavour === "myoxus:calc-table",
          items: options.slashMenuItems ?? [],
        }),
      ]);
  }
}
