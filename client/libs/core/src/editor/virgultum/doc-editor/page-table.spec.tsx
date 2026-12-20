// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { Framework, FrameworkRoot } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  ColumnMinWidth,
  ColumnResizeMaxWidth,
} from "@virgultum/content/page-table";
import {
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
  TableBlockSchemaExtension,
  type TableBlockModel,
} from "@virgultum/core/models";
import { Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import PageTable from "./page-table";

vi.mock("@myoxus/i18n", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/i18n")>();
  return {
    ...actual,
    useI18n: () =>
      new Proxy(
        {},
        {
          get: (_target, key) => () => String(key),
        },
      ),
  };
});

let disposeResources: Array<() => void> = [];

afterEach(() => {
  cleanup();
  for (const dispose of disposeResources.splice(0)) {
    dispose();
  }
  vi.restoreAllMocks();
});

function createWidePageTable(widths: number[]) {
  const workspace = new TestWorkspace({ id: "page-table-scroll-resize-spec" });
  workspace.storeExtensions = [
    RootBlockSchemaExtension,
    NoteBlockSchemaExtension,
    ParagraphBlockSchemaExtension,
    TableBlockSchemaExtension,
  ];
  workspace.meta.initialize();
  const doc = workspace.createDoc("page-table-test");
  doc.load();
  const store = doc.getStore();
  const rootId = store.addBlock("myoxus:page");
  const noteId = store.addBlock("myoxus:note", {}, rootId);

  const columns: Record<
    string,
    { columnId: string; order: string; width?: number }
  > = {};
  const cells: Record<string, { text: Text }> = {};
  widths.forEach((width, index) => {
    const columnId = `c${index + 1}`;
    columns[columnId] = {
      columnId,
      order: `a${index}`,
      width,
    };
    cells[`r1:${columnId}`] = { text: new Text(`Header ${index + 1}`) };
    cells[`r2:${columnId}`] = { text: new Text(`Cell ${index + 1}`) };
  });

  const tableId = store.addBlock(
    "myoxus:table",
    {
      headerRows: 1,
      rows: {
        r1: { rowId: "r1", order: "a0" },
        r2: { rowId: "r2", order: "a1" },
      },
      columns,
      cells,
    },
    noteId,
  );
  const model = store.getModelById<TableBlockModel>(tableId)!;
  disposeResources.push(() => workspace.dispose());
  return { model, store };
}

function renderPageTable(
  model: TableBlockModel,
  options?: {
    readonly?: boolean;
    onLinkContextMenu?: (anchor: import("./page-link").LinkAnchor) => void;
  },
) {
  const framework = new Framework();
  const provider = framework.provider();
  disposeResources.push(() => provider.dispose());
  return render(
    <MyoxusUIProvider>
      <FrameworkRoot framework={provider}>
        <PageTable
          model={model}
          readonly={options?.readonly ?? false}
          onLinkContextMenu={options?.onLinkContextMenu}
        />
      </FrameworkRoot>
    </MyoxusUIProvider>,
  );
}

describe("PageTable horizontal scroll and rightmost column resize", () => {
  test("mounts wide tables inside a horizontal TableScrollContainer with table-sized ScrollArea content", () => {
    const { model } = createWidePageTable([280, 280, 180, 180, 180]);
    const { container } = renderPageTable(model);

    const tableHost = container.querySelector<HTMLElement>("[data-page-table]");
    expect(tableHost).not.toBeNull();

    const scrollContainer = tableHost!.querySelector<HTMLElement>(
      '[data-myoxus-ui-role="page-table-scroll-container"]',
    );
    expect(scrollContainer).not.toBeNull();
    expect(scrollContainer!.style.contain).toBe("inline-size");

    const viewport = scrollContainer!.querySelector<HTMLElement>(
      ".mantine-ScrollArea-viewport",
    );
    expect(viewport).not.toBeNull();
    expect(viewport!.getAttribute("data-scrollbars")).toBe("x");

    const content = scrollContainer!.querySelector<HTMLElement>(
      ".mantine-ScrollArea-content",
    );
    expect(content).not.toBeNull();
    expect(content!.style.display).toBe("table");
    expect(content!.style.minWidth).toBe("100%");
    expect(content!.querySelector("[data-table-scroll-pad]")).not.toBeNull();
  });

  test("widens the rightmost column past its 280px default width via window pointer drag", () => {
    const { model } = createWidePageTable([280, 280]);
    const { container } = renderPageTable(model);

    const headerCells = Array.from(
      container.querySelectorAll<HTMLElement>(
        "thead tr:first-child > [data-table-cell]",
      ),
    );
    const rightmostCell = headerCells.at(-1)!;
    const resizer =
      rightmostCell.querySelector<HTMLElement>("[data-col-resizer]")!;
    vi.spyOn(rightmostCell, "getBoundingClientRect").mockReturnValue(
      new DOMRect(280, 0, 280, 39),
    );

    // Non-primary button must not initiate a column resize.
    fireEvent.pointerDown(resizer, { button: 2, clientX: 560, pointerId: 1 });
    fireEvent.pointerMove(window, { clientX: 700, pointerId: 1 });
    fireEvent.pointerUp(window, { clientX: 700, pointerId: 1 });
    expect(model.props.columns.c2.width).toBe(280);

    // Primary drag right must widen beyond 240px and 280px without snapping down.
    fireEvent.pointerDown(resizer, { button: 0, clientX: 560, pointerId: 2 });
    fireEvent.pointerMove(window, { clientX: 710, pointerId: 2 });
    expect(rightmostCell.style.width).toBe("430px");
    expect(rightmostCell.style.maxWidth).toBe("430px");

    fireEvent.pointerUp(window, { clientX: 710, pointerId: 2 });
    expect(model.props.columns.c2.width).toBe(430);
  });

  test("clamps manual column resizing between ColumnMinWidth and ColumnResizeMaxWidth", () => {
    const { model } = createWidePageTable([120, 200]);
    const { container } = renderPageTable(model);

    const rightmostCell = Array.from(
      container.querySelectorAll<HTMLElement>(
        "thead tr:first-child > [data-table-cell]",
      ),
    ).at(-1)!;
    const resizer =
      rightmostCell.querySelector<HTMLElement>("[data-col-resizer]")!;
    vi.spyOn(rightmostCell, "getBoundingClientRect").mockReturnValue(
      new DOMRect(120, 0, 200, 39),
    );

    fireEvent.pointerDown(resizer, { button: 0, clientX: 320, pointerId: 3 });
    fireEvent.pointerMove(window, { clientX: 100, pointerId: 3 });
    fireEvent.pointerUp(window, { clientX: 100, pointerId: 3 });
    expect(model.props.columns.c2.width).toBe(ColumnMinWidth);

    vi.spyOn(rightmostCell, "getBoundingClientRect").mockReturnValue(
      new DOMRect(120, 0, 200, 39),
    );
    fireEvent.pointerDown(resizer, { button: 0, clientX: 320, pointerId: 4 });
    fireEvent.pointerMove(window, { clientX: 5000, pointerId: 4 });
    fireEvent.pointerUp(window, { clientX: 5000, pointerId: 4 });
    expect(model.props.columns.c2.width).toBe(ColumnResizeMaxWidth);
  });

  test("suppresses cell selection in readonly mode and opens link popover on right-click", () => {
    const { model } = createWidePageTable([140, 180]);
    const cellText = model.props.cells["r1:c1"].text;
    cellText.format(0, cellText.length, { link: "https://example.org/table" });
    const onLinkContextMenu = vi.fn();

    const { container } = renderPageTable(model, {
      readonly: true,
      onLinkContextMenu,
    });

    const tableRoot =
      container.querySelector<HTMLElement>("[data-page-table]")!;
    expect(tableRoot.getAttribute("data-readonly")).toBe("true");

    const firstCell =
      container.querySelector<HTMLElement>("[data-table-cell]")!;
    fireEvent.pointerDown(firstCell, { button: 0 });
    fireEvent.click(firstCell);
    expect(container.querySelectorAll('[data-area="selected"]')).toHaveLength(
      0,
    );

    const anchor =
      container.querySelector<HTMLAnchorElement>("[data-page-link]")!;
    expect(anchor.getAttribute("href")).toBe("https://example.org/table");
    fireEvent.contextMenu(anchor);
    expect(onLinkContextMenu).toHaveBeenCalledTimes(1);
    expect(onLinkContextMenu.mock.calls[0][0].url).toBe(
      "https://example.org/table",
    );
  });
});
