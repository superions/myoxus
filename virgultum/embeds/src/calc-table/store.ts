// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  type StoreExtensionContext,
  StoreExtensionProvider,
} from "@virgultum/core/extensions";
import { CalcTableBlockSchemaExtension } from "@virgultum/core/models";
import {
  BlockHtmlAdapterExtension,
  BlockMarkdownAdapterExtension,
  BlockPlainTextAdapterExtension,
  type BlockMarkdownAdapterMatcher,
} from "@virgultum/core/adapters";
import type { ServiceProvider } from "@virgultum/core/primitives/di";
import {
  editorMessage,
  EditorI18nProvider,
  resolveEditorMessage,
} from "@virgultum/core/services/data";

export {
  CalcTableBlockModel,
  CalcTableBlockSchema,
  type CalcTableBlockProps,
} from "@virgultum/core/models";

// Static formats have no authority to open a live workbook. Never read a
// display hint or a cached value from potentially untrusted snapshot props.
const fromMatch: BlockMarkdownAdapterMatcher["fromMatch"] = ({ node }) =>
  node.flavour === "myoxus:calc-table";
const reference = {
  flavour: "myoxus:calc-table",
  fromMatch,
  toMatch: () => false,
  toBlockSnapshot: {},
};
export const unavailable = editorMessage(
  "com.myoxus.reference.target-unavailable",
  "Target unavailable",
);
function text(provider?: ServiceProvider) {
  return {
    type: "text" as const,
    value: resolveEditorMessage(
      unavailable,
      provider?.getOptional(EditorI18nProvider) ?? undefined,
    ),
  };
}
const adapters = [
  BlockMarkdownAdapterExtension({
    ...reference,
    fromBlockSnapshot: {
      enter: (_, ctx) => {
        ctx.walkerContext
          .openNode(
            { type: "paragraph", children: [text(ctx.scopeProvider)] },
            "children",
          )
          .closeNode();
        ctx.walkerContext.skipAllChildren();
      },
    },
  }),
  BlockHtmlAdapterExtension({
    ...reference,
    fromBlockSnapshot: {
      enter: (_, ctx) => {
        ctx.walkerContext
          .openNode(
            {
              type: "element",
              tagName: "p",
              properties: {},
              children: [text(ctx.scopeProvider)],
            },
            "children",
          )
          .closeNode();
        ctx.walkerContext.skipAllChildren();
      },
    },
  }),
  BlockPlainTextAdapterExtension({
    ...reference,
    fromBlockSnapshot: {
      enter: (_, ctx) => {
        ctx.textBuffer.content += text(ctx.scopeProvider).value + "\n";
        ctx.walkerContext.skipAllChildren();
      },
    },
  }),
];
export class CalcTableStoreExtension extends StoreExtensionProvider {
  override name = "myoxus-calc-table";
  override setup(context: StoreExtensionContext) {
    super.setup(context);
    context.register(CalcTableBlockSchemaExtension);
    context.register(adapters);
  }
}
