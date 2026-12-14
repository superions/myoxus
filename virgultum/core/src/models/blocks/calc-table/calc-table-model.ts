// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  BlockModel,
  BlockSchemaExtension,
  defineBlockSchema,
} from "../../../store/index";

/** A Page stores a reference and presentation only. The server resolves
 * the sheet, current rectangle, title and cells for each authorized reader. */
export type CalcTableBlockProps = {
  workbookId: string;
  anchorId: string;
  height?: number;
  includePublicValues?: boolean;
  showGridlines?: boolean;
  showHeaders?: boolean;
};
export class CalcTableBlockModel extends BlockModel<CalcTableBlockProps> {}
export const CalcTableBlockSchema = defineBlockSchema({
  flavour: "myoxus:calc-table",
  props: (): CalcTableBlockProps => ({
    workbookId: "",
    anchorId: "",
    height: undefined,
    includePublicValues: false,
    showGridlines: undefined,
    showHeaders: undefined,
  }),
  metadata: {
    role: "content",
    version: 1,
    parent: ["myoxus:note"],
    children: [],
  },
  toModel: () => new CalcTableBlockModel(),
});
export const CalcTableBlockSchemaExtension =
  BlockSchemaExtension(CalcTableBlockSchema);
