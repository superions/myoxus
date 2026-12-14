// SPDX-License-Identifier: AGPL-3.0-or-later
import type { ExtensionType } from "@virgultum/core/store";
import { createIdentifier } from "@virgultum/core/primitives/di";
import type { WorkbookHost } from "../workbook/contract";
import { WorkbookSession } from "../workbook/session";

const hostId = createIdentifier<WorkbookHost>("workbook-host");

/** Register only on the container owned by the mounted workbook view. */
export function workbookExtension(host: WorkbookHost): ExtensionType {
  return {
    setup(container) {
      container.addImpl(hostId, host).add(WorkbookSession, [hostId]);
    },
  };
}
export { WorkbookSession };
export type { PaintedCell, Viewport } from "../workbook/session";
export type * from "../workbook/contract";
export type { ClipboardData } from "../workbook/clipboard";
export { addressName, columnName, parseAddress } from "../workbook/geometry";
