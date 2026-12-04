// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// @vitest-environment happy-dom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { I18nextProvider, getOrCreateI18n } from "@myoxus/i18n";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  DefaultEditorI18nService,
  interpolateEditorMessage,
  presentToolbarActions,
  ToolbarContext,
} from "@virgultum/core/services";
import { createHighlightActionGroup } from "../../../../../../../../virgultum/editor/all/src/blocks/root/configs/root-toolbar";
import { signal } from "@preact/signals-core";
import { afterEach, expect, it, vi } from "vitest";
import de from "../../../../../../i18n/src/resources/de.json";
import fr from "../../../../../../i18n/src/resources/fr.json";
import { EditorFrameNavigator } from "./frame-navigator";
import { EditorCanvasTool } from "./canvas-toolbar";
import { renderControl } from "./selection-toolbar";
import { SelectionActions } from "./selection-toolbar/block-actions";
import { buildMermaidSeniorTool } from "../../../../../../../../virgultum/editor/blocks/mermaid/src/edgeless-toolbar/mermaid-edgeless-toolbar";

vi.unmock("@myoxus/i18n");
afterEach(cleanup);

// Highlight localization coverage follows the actual native consuming renderer.
it("localizes mounted highlight choices without translating the saved CSS value", async () => {
  const locale$ = signal<"de" | "fr">("de");
  const locales = { de, fr };
  const i18n = new DefaultEditorI18nService({
    locale$,
    translate: ({ key, values }) =>
      interpolateEditorMessage(
        (locales[locale$.value] as Record<string, string>)[key] ?? key,
        values,
      ),
  });
  const styles: unknown[] = [];
  const chain = {
    pipe(_command: unknown, input?: { styles?: unknown }) {
      if (input?.styles) styles.push(input.styles);
      return chain;
    },
    try(build: (chain: unknown) => unknown) {
      build(chain);
      return chain;
    },
    run: () => [true, {}],
  };
  const context = Object.create(ToolbarContext.prototype) as ToolbarContext;
  Object.defineProperties(context, {
    std: { value: { getOptional: () => i18n } },
    chain: { value: chain },
  });
  const actions = () =>
    presentToolbarActions([createHighlightActionGroup().actions[0]], context);
  const view = () => (
    <MyoxusUIProvider>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <SelectionActions actions={actions()} renderControl={renderControl} />
      </I18nextProvider>
    </MyoxusUIProvider>
  );
  const mounted = render(view());
  fireEvent.click(screen.getByRole("button"));
  expect(
    (
      await screen.findByRole("menuitem", {
        name: de["com.myoxus.editor.table.color.red"],
      })
    ).textContent,
  ).toContain(de["com.myoxus.editor.table.color.red"]);
  locale$.value = "fr";
  mounted.rerender(view());
  fireEvent.click(
    await screen.findByRole("menuitem", {
      name: fr["com.myoxus.editor.table.color.red"],
    }),
  );
  expect(styles.length).toBeGreaterThan(0);
  for (const value of styles)
    expect(value).toEqual({
      color: "var(--myoxus-text-highlight-foreground-red)",
    });
});

it("suppresses trailing click after drag-reorder in EditorFrameNavigator and guards IME rename", () => {
  const select = vi.fn();
  const reorderFrames = vi.fn();
  const renameFrame = vi.fn();
  const snapshot = {
    frames: [
      {
        id: "frame-1",
        index: 0,
        presentationIndex: "a0",
        title: "Frame 1",
        selected: true,
        xywh: "[0,0,400,300]",
      },
      {
        id: "frame-2",
        index: 1,
        presentationIndex: "a1",
        title: "Frame 2",
        selected: true,
        xywh: "[500,0,400,300]",
      },
    ],
    selectedIds: ["frame-1", "frame-2"],
    readonly: false,
    settings: { darkBackground: true, fillScreen: false, hideToolbar: false },
  };
  const controller = {
    subscribe: () => () => {},
    getSnapshot: () => snapshot,
    mountPreview: () => () => {},
    select,
    clearSelection: vi.fn(),
    fitFrame: vi.fn(),
    renameFrame,
    reorderFrames,
  };

  render(
    <MyoxusUIProvider>
      <EditorFrameNavigator
        controller={controller as never}
        emptyLabel="Empty"
      />
    </MyoxusUIProvider>,
  );

  const list = screen.getByTestId("frame-navigator-list");
  list.getBoundingClientRect = () => new DOMRect(0, 0, 280, 400);
  const triggers = screen.getAllByTestId("frame-preview-trigger");
  const firstPreviewHost = triggers[0];

  fireEvent.mouseDown(firstPreviewHost, {
    button: 0,
    clientX: 50,
    clientY: 50,
  });
  fireEvent.mouseMove(document, { clientX: 50, clientY: 120 });
  expect(screen.getByTestId("frame-drag-ghost")).toBeTruthy();
  expect(screen.getByTestId("frame-drag-count").textContent).toBe("2");

  fireEvent.mouseUp(document);
  // Trailing browser click right after drag-end mouseup must NOT deselect!
  fireEvent.click(firstPreviewHost);
  expect(select).not.toHaveBeenCalled();
  expect(reorderFrames).toHaveBeenCalledOnce();

  // Safari/WebKit IME composition guard on inline rename
  fireEvent.doubleClick(screen.getByText("Frame 1"));
  const input = screen.getByDisplayValue("Frame 1");
  fireEvent.compositionStart(input);
  fireEvent.keyDown(input, { key: "Enter" });
  expect(renameFrame).not.toHaveBeenCalled();
  fireEvent.compositionEnd(input);
  fireEvent.keyDown(input, { key: "Enter" });
  expect(renameFrame).toHaveBeenCalledWith("frame-1", "Frame 1");
});

it("renders Diagram templates through the uniform Canvas dock MenuTrigger without CSS scale overrides", async () => {
  const block = {
    store: { readonly: false },
    std: {
      getOptional: () => undefined,
      provider: { getAll: () => new Map() },
    },
  };
  const built = buildMermaidSeniorTool({
    block: block as never,
    gfx: {} as never,
    closeActivePopover: vi.fn(),
  });
  expect(built.content.type).toBe("control");
  if (built.content.type !== "control") return;

  expect(built.content.controls.action.icon).toBe("DiagramIcon");
  expect(built.content.controls.nativeArtwork).toBeUndefined();
  expect(built.content.controls.artworkBounds).toBeUndefined();

  render(
    <MyoxusUIProvider>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <EditorCanvasTool
          action={{
            id: "canvas-template",
            icon: "LayoutTemplateIcon",
            label: "Template",
            disabled: false,
          }}
          expanded={false}
        />
        <EditorCanvasTool {...built.content.controls} />
      </I18nextProvider>
    </MyoxusUIProvider>,
  );

  const templateBtn = screen.getByTestId("canvas-template");
  const diagramBtn = screen.getByTestId(
    "myoxus-mermaid-edgeless-toolbar-button",
  );
  // Both render through MenuTrigger (leading 20×20 icon + trailing chevron, zero CSS scale hacks).
  expect(diagramBtn.tagName).toBe("BUTTON");
  expect(diagramBtn.querySelectorAll("svg").length).toBe(
    templateBtn.querySelectorAll("svg").length,
  );
  expect(diagramBtn.querySelectorAll("svg").length).toBe(2);
  expect(diagramBtn.innerHTML).not.toContain("scale(");

  fireEvent.click(diagramBtn);
  expect(
    (await screen.findByRole("menuitem", { name: "Processes" })).tagName,
  ).toBeDefined();
});
