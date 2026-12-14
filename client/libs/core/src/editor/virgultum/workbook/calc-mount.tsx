// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type { FrameworkProvider } from "@myoxus/infra";
import { WorkspaceServerService } from "../../../modules/server";
import type { MountReactPortal } from "../../portal";
import type { CalcTableOptions } from "@virgultum/embeds/view";
import { editorMessage } from "@virgultum/core/services/data";
import type { BlockModel } from "@virgultum/core/store";
import { lazy, Suspense } from "react";

const Picker = lazy(() => import("./calc-picker"));
const Table = lazy(() => import("./calc-table"));

export function CalcPicker(props: { model: BlockModel; close: () => void }) {
  return (
    <Suspense fallback={null}>
      <Picker {...props} />
    </Suspense>
  );
}

/** Native anchors use the same React provider tree as the plain Page. */
export function calcTableOptions(
  framework: FrameworkProvider,
  mount: MountReactPortal,
): CalcTableOptions {
  if (!framework.get(WorkspaceServerService).server) return {};
  return {
    mount: (anchor, model) =>
      mount(
        anchor,
        <Suspense fallback={null}>
          <Table model={model} readonly={model.store.readonly} />
        </Suspense>,
      ),
    slashMenuItems: [
      {
        id: "calc-table",
        icon: "FileIconXlsxIcon",
        label: editorMessage(
          "com.myoxus.calc-table.title",
          "Calculation table",
        ),
        description: editorMessage(
          "com.myoxus.calc-table.description",
          "Create a live calculation table or embed a spreadsheet range on this page.",
        ),
        group: {
          id: "content-media",
          label: editorMessage(
            "com.myoxus.editor.group.content-media",
            "Content",
          ),
          order: 5,
          itemOrder: 8,
        },
        searchAlias: [
          "calc",
          "calculation",
          "spreadsheet",
          "rechentabelle",
          "tabellenkalkulation",
          "berechnung",
          "kalkulation",
          "tableur",
          "hoja",
          "excel",
          "xlsx",
          "workbook",
          "arbeitsmappe",
        ],
        when: ({ model }) => !model.store.readonly,
        action: ({ model, std }) => {
          const dispose = mount(
            std.host,
            <CalcPicker model={model} close={() => dispose()} />,
          );
        },
      },
    ],
  };
}
