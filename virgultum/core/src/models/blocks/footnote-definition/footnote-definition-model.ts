// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  BlockModel,
  BlockSchemaExtension,
  defineBlockSchema,
} from "../../../store/index";

export type FootnotePlacement = "footnote" | "endnote";
export type EndnoteNumberStyle = "decimal" | "lower-roman";

/** Absence in existing native snapshots means footnote; malformed values stay invalid. */
export function footnotePlacement(
  value: unknown,
): FootnotePlacement | undefined {
  return value === undefined || value === "footnote"
    ? "footnote"
    : value === "endnote"
      ? "endnote"
      : undefined;
}

/** Endnote numbering style; absent defaults to decimal (`[E1]`). */
export function endnoteNumberStyle(value: unknown): EndnoteNumberStyle {
  return value === "lower-roman" ? "lower-roman" : "decimal";
}

export type FootnoteDefinitionProps = {
  label: string;
  placement: FootnotePlacement;
  /** Endnote numbering format; omitted for default decimal (`[E1]`). */
  numberStyle?: EndnoteNumberStyle;
};

/** Ordinary editable children remain in the parent's Yjs tree and history. */
export const FootnoteDefinitionBlockSchema = defineBlockSchema({
  flavour: "myoxus:footnote-definition",
  props: (): FootnoteDefinitionProps => ({
    label: "",
    placement: "footnote",
    numberStyle: undefined,
  }),
  metadata: {
    version: 1,
    role: "content",
    parent: ["myoxus:note"],
    children: [
      "myoxus:paragraph",
      "myoxus:list",
      "myoxus:code",
      "myoxus:table",
      "myoxus:image",
      "myoxus:mermaid",
      "myoxus:latex",
      "myoxus:callout",
      "myoxus:annotation",
      "myoxus:divider",
    ],
  },
  toModel: () => new FootnoteDefinitionBlockModel(),
});
export const FootnoteDefinitionBlockSchemaExtension = BlockSchemaExtension(
  FootnoteDefinitionBlockSchema,
);
export class FootnoteDefinitionBlockModel extends BlockModel<FootnoteDefinitionProps> {}
